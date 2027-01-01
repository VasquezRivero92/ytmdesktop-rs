use crate::ui::icons;
use crate::ui::theme::{ThemePalette, STREAM_ACCENT_SWATCHES};
use egui::{
    pos2, vec2, Align, Color32, CornerRadius, Layout, Painter, Rect, RichText, ScrollArea, Sense,
    Slider, Stroke, Ui, Vec2,
};
use ytmd_core::{AccountInfo, AppConfig, AppLanguage, ThemePreset};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsTab {
    #[default]
    General,
    Appearance,
    Playback,
    Integrations,
    Shortcuts,
    Network,
    Account,
    About,
}

pub struct SettingsUiState {
    pub tab: SettingsTab,
    pub search_query: String,
    pub lastfm_token_pending: Option<String>,
    pub lastfm_status: String,
    pub cookie_draft: String,
    pub account_info: Option<AccountInfo>,
    pub account_importing: bool,
    pub account_status: String,
    pub imported_summary: Option<String>,
}

impl Default for SettingsUiState {
    fn default() -> Self {
        Self {
            tab: SettingsTab::General,
            search_query: String::new(),
            lastfm_token_pending: None,
            lastfm_status: String::new(),
            cookie_draft: String::new(),
            account_info: None,
            account_importing: false,
            account_status: String::new(),
            imported_summary: None,
        }
    }
}

pub struct SettingsActions {
    pub save_config: bool,
    pub reload_integrations: bool,
    pub reload_hotkeys: bool,
    pub check_updates: bool,
    pub update_cookie: bool,
    pub open_ytm_login: bool,
    pub open_google_console: bool,
    pub start_browser_login: bool,
    pub start_oauth_web_login: bool,
    pub logout: bool,
    pub verify_and_import_account: bool,
    pub lastfm_start_auth: bool,
    pub lastfm_complete_auth: bool,
}

fn stream_toggle(ui: &mut Ui, on: &mut bool, palette: &ThemePalette) -> bool {
    let desired = vec2(42.0, 22.0);
    let (rect, mut resp) = ui.allocate_exact_size(desired, Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let track_bg = if *on {
        palette.accent
    } else if resp.hovered() {
        palette.bg_pill_hover
    } else {
        palette.bg_pill
    };
    ui.painter()
        .rect_filled(rect, CornerRadius::same(11), track_bg);
    let knob_x = if *on {
        rect.right() - 11.0
    } else {
        rect.left() + 11.0
    };
    ui.painter()
        .circle_filled(pos2(knob_x, rect.center().y), 8.0, Color32::WHITE);
    resp.changed()
}

fn setting_row(
    ui: &mut Ui,
    title: &str,
    description: &str,
    palette: &ThemePalette,
    divider: bool,
    right_widget: impl FnOnce(&mut Ui),
) {
    if ui.available_width() < 570. {
        ui.label(
            RichText::new(title)
                .color(palette.text_primary)
                .size(13.5)
                .strong(),
        );
        if !description.is_empty() {
            ui.label(
                RichText::new(description)
                    .color(palette.text_secondary)
                    .size(11.5),
            );
        }
        ui.add_space(4.);
        ui.horizontal_wrapped(right_widget);
    } else {
        ui.horizontal(|ui| {
            ui.set_min_height(46.0);
            let avail = ui.available_width();
            let left_w = (avail * 0.58).max(180.0);
            ui.allocate_ui_with_layout(
                Vec2::new(left_w, 42.0),
                Layout::top_down(Align::LEFT),
                |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(
                        RichText::new(title)
                            .color(palette.text_primary)
                            .size(13.5)
                            .strong(),
                    );
                    if !description.is_empty() {
                        ui.label(
                            RichText::new(description)
                                .color(palette.text_secondary)
                                .size(11.5),
                        );
                    }
                },
            );
            ui.with_layout(Layout::right_to_left(Align::Center), right_widget);
        });
    }
    if divider {
        ui.add_space(6.0);
        let r = ui.available_rect_before_wrap();
        ui.painter().line_segment(
            [pos2(r.left(), r.top()), pos2(r.right(), r.top())],
            Stroke::new(1.0_f32, palette.border_subtle),
        );
        ui.add_space(8.0);
    }
}

fn settings_card(ui: &mut Ui, palette: &ThemePalette, add_contents: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .fill(palette.bg_surface)
        .stroke(Stroke::new(1.0_f32, palette.border_subtle))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(egui::Margin::symmetric(18, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add_contents(ui);
        });
}

fn segmented_pill<T: PartialEq + Copy>(
    ui: &mut Ui,
    current: &mut T,
    options: &[(T, &str)],
    palette: &ThemePalette,
) -> bool {
    let mut changed = false;
    egui::Frame::new()
        .fill(palette.bg_elevated)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(3.0)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (val, label) in options {
                    let active = *current == *val;
                    let fill = if active {
                        palette.accent
                    } else {
                        Color32::TRANSPARENT
                    };
                    let fg = if active {
                        Color32::WHITE
                    } else {
                        palette.text_secondary
                    };
                    if ui
                        .add(
                            egui::Button::new(RichText::new(*label).color(fg).size(12.5).strong())
                                .fill(fill)
                                .stroke(Stroke::NONE)
                                .corner_radius(CornerRadius::same(8))
                                .min_size(Vec2::new(0.0, 28.0)),
                        )
                        .clicked()
                        && *current != *val
                    {
                        *current = *val;
                        changed = true;
                    }
                }
            });
        });
    changed
}

pub fn render_settings(
    ui: &mut Ui,
    cfg: &mut AppConfig,
    ui_state: &mut SettingsUiState,
    palette: &ThemePalette,
) -> SettingsActions {
    let mut actions = SettingsActions {
        save_config: false,
        reload_integrations: false,
        reload_hotkeys: false,
        check_updates: false,
        update_cookie: false,
        open_ytm_login: false,
        open_google_console: false,
        start_browser_login: false,
        start_oauth_web_login: false,
        logout: false,
        verify_and_import_account: false,
        lastfm_start_auth: false,
        lastfm_complete_auth: false,
    };

    type SettingsTabEntry = (
        SettingsTab,
        &'static str,
        &'static str,
        fn(&Painter, Rect, Color32),
    );
    let tabs: [SettingsTabEntry; 8] = [
        (
            SettingsTab::General,
            "General",
            "general bandeja tray notificaciones inicio descargas",
            icons::draw_palette,
        ),
        (
            SettingsTab::Appearance,
            "Apariencia",
            "apariencia tema color acento idioma escala visualizador",
            icons::draw_sliders,
        ),
        (
            SettingsTab::Playback,
            "Audio y Reproducción",
            "audio reproduccion crossfade volumen sponsorblock letras karaoke",
            icons::draw_disc,
        ),
        (
            SettingsTab::Integrations,
            "Integraciones",
            "integraciones discord companion server lastfm listenbrainz smtc",
            icons::draw_plug,
        ),
        (
            SettingsTab::Shortcuts,
            "Atajos",
            "atajos teclado shortcuts play pause volumen",
            icons::draw_keyboard,
        ),
        (
            SettingsTab::Network,
            "Red y Privacidad",
            "red proxy socks5 http seguridad credenciales",
            icons::draw_globe,
        ),
        (
            SettingsTab::Account,
            "Cuenta YTM",
            "cuenta google login oauth cookie biblioteca",
            icons::draw_user,
        ),
        (
            SettingsTab::About,
            "Acerca de",
            "acerca version rust egui rodio",
            icons::draw_info,
        ),
    ];

    let narrow = ui.available_width() < 780. || ui.available_height() < 446.;
    if narrow {
        egui::ComboBox::from_id_salt("settings_category")
            .width(ui.available_width().min(330.))
            .selected_text(
                tabs.iter()
                    .find(|row| row.0 == ui_state.tab)
                    .map_or("Ajustes", |row| row.1),
            )
            .show_ui(ui, |ui| {
                for (tab, label, _, _) in &tabs {
                    ui.selectable_value(&mut ui_state.tab, *tab, *label);
                }
            });
        ui.add_space(8.);
    }
    let total_avail = ui.available_size();
    let left_col_w = 204.;
    let right_col_w = if narrow {
        total_avail.x
    } else {
        total_avail.x - left_col_w - 34.
    };
    ui.horizontal_top(|ui| {
        if !narrow{
        // LEFT COLUMN: Search settings + vertical icon category list (Stream-Tube style)
        ui.allocate_ui_with_layout(
            Vec2::new(left_col_w, total_avail.y),
            Layout::top_down(Align::LEFT),
            |ui| {
                // Rounded pill search box
                egui::Frame::new()
                    .fill(if palette.is_light {
                        Color32::WHITE
                    } else {
                        Color32::from_rgb(18, 18, 18)
                    })
                    .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                    .corner_radius(CornerRadius::same(18))
                    .inner_margin(egui::Margin::symmetric(12, 6))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (ic_r, _) =
                                ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                            icons::draw_search(ui.painter(), ic_r, palette.text_secondary);
                            ui.add_space(4.0);
                            ui.add(
                                egui::TextEdit::singleline(&mut ui_state.search_query)
                                    .frame(false)
                                    .hint_text("Buscar ajustes")
                                    .desired_width(left_col_w - 56.0),
                            );
                        });
                    });

                ui.add_space(12.0);
                let q = ui_state.search_query.trim().to_ascii_lowercase();

                for (tab, label, keywords, draw_icon) in tabs {
                    if !q.is_empty()
                        && !label.to_ascii_lowercase().contains(&q)
                        && !keywords.contains(&q)
                    {
                        continue;
                    }
                    let active = ui_state.tab == tab;
                    let (rect, resp) =
                        ui.allocate_exact_size(Vec2::new(left_col_w, 40.0), Sense::click());
                    let fill = if active {
                        palette.bg_elevated
                    } else if resp.hovered() {
                        palette.bg_hover
                    } else {
                        Color32::TRANSPARENT
                    };
                    if fill != Color32::TRANSPARENT {
                        ui.painter().rect_filled(rect, CornerRadius::same(10), fill);
                    }
                    let icon_rect =
                        Rect::from_min_size(rect.min + Vec2::new(12.0, 10.0), Vec2::splat(20.0));
                    draw_icon(
                        ui.painter(),
                        icon_rect,
                        if active {
                            palette.accent
                        } else {
                            palette.text_secondary
                        },
                    );
                    ui.painter().text(
                        rect.min + Vec2::new(42.0, 20.0),
                        egui::Align2::LEFT_CENTER,
                        label,
                        egui::FontId::proportional(13.5),
                        if active {
                            palette.text_primary
                        } else {
                            palette.text_secondary
                        },
                    );
                    if resp.clicked() {
                        ui_state.tab = tab;
                    }
                    ui.add_space(2.0);
                }
            },
        );

        ui.add_space(24.0);}

        // RIGHT COLUMN: Section title + rounded card with clean rows
        ui.allocate_ui_with_layout(
            Vec2::new(right_col_w, total_avail.y),
            Layout::top_down(Align::LEFT),
            |ui| {
                let heading = match ui_state.tab {
                    SettingsTab::General => "General",
                    SettingsTab::Appearance => "Apariencia",
                    SettingsTab::Playback => "Audio y Reproducción",
                    SettingsTab::Integrations => "Integraciones",
                    SettingsTab::Shortcuts => "Atajos de teclado",
                    SettingsTab::Network => "Red y Privacidad",
                    SettingsTab::Account => "Cuenta de YouTube Music",
                    SettingsTab::About => "Acerca de YouTube Music Desktop",
                };
                ui.label(
                    RichText::new(heading)
                        .color(palette.text_primary)
                        .size(24.0)
                        .strong(),
                );
                ui.add_space(14.0);

                ScrollArea::vertical()
                    .id_salt("settings_right_scroll")
                    .show(ui, |ui| match ui_state.tab {
                        SettingsTab::General => {
                            settings_card(ui, palette, |ui| {
                                // Account quick row (like Stream-Tube's top row in General)
                                let connected_label = ui_state
                                    .account_info
                                    .as_ref()
                                    .map(|a| format!("Conectado como {}", a.name))
                                    .unwrap_or_else(|| {
                                        "Recomendaciones personales, playlists, Me gusta e historial"
                                            .to_string()
                                    });
                                setting_row(
                                    ui,
                                    "Cuenta de YouTube Music",
                                    &connected_label,
                                    palette,
                                    true,
                                    |ui| {
                                        let btn_lbl = if ui_state.account_info.is_some() {
                                            "Gestionar"
                                        } else {
                                            "Iniciar sesión"
                                        };
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new(btn_lbl)
                                                        .color(palette.text_primary)
                                                        .size(12.5),
                                                )
                                                .fill(palette.bg_elevated)
                                                .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                                                .corner_radius(CornerRadius::same(16))
                                                .min_size(Vec2::new(0.0, 32.0)),
                                            )
                                            .clicked()
                                        {
                                            if ui_state.account_info.is_some() {
                                                ui_state.tab = SettingsTab::Account;
                                            } else {
                                                actions.start_browser_login = true;
                                            }
                                        }
                                    },
                                );

                                setting_row(
                                    ui,
                                    "Minimizar a la bandeja al cerrar",
                                    "Mantiene la música reproduciéndose en segundo plano",
                                    palette,
                                    true,
                                    |ui| {
                                        if stream_toggle(
                                            ui,
                                            &mut cfg.general.hide_to_tray_on_close,
                                            palette,
                                        ) {
                                            actions.save_config = true;
                                        }
                                    },
                                );

                                setting_row(
                                    ui,
                                    "Notificación al cambiar de canción",
                                    "Muestra una notificación nativa del sistema",
                                    palette,
                                    true,
                                    |ui| {
                                        if stream_toggle(
                                            ui,
                                            &mut cfg.general.show_notification_on_song_change,
                                            palette,
                                        ) {
                                            actions.save_config = true;
                                        }
                                    },
                                );

                                setting_row(
                                    ui,
                                    "Iniciar minimizado",
                                    "Abre la aplicación directamente en la bandeja del sistema",
                                    palette,
                                    true,
                                    |ui| {
                                        if stream_toggle(
                                            ui,
                                            &mut cfg.general.start_minimized,
                                            palette,
                                        ) {
                                            actions.save_config = true;
                                        }
                                    },
                                );

                                setting_row(
                                    ui,
                                    "Iniciar con Windows",
                                    "Lanza YouTube Music Desktop automáticamente al iniciar sesión",
                                    palette,
                                    true,
                                    |ui| {
                                        if stream_toggle(ui, &mut cfg.general.autostart, palette) {
                                            actions.save_config = true;
                                            actions.reload_integrations = true;
                                        }
                                    },
                                );

                                setting_row(
                                    ui,
                                    "Carpeta de descargas offline",
                                    "Deja vacío para usar la carpeta predeterminada",
                                    palette,
                                    false,
                                    |ui| {
                                        let mut dl_str =
                                            cfg.general.downloads_dir.clone().unwrap_or_default();
                                        if ui
                                            .add(
                                                egui::TextEdit::singleline(&mut dl_str)
                                                    .hint_text("Predeterminada")
                                                    .desired_width(210.0),
                                            )
                                            .changed()
                                        {
                                            cfg.general.downloads_dir = if dl_str.trim().is_empty()
                                            {
                                                None
                                            } else {
                                                Some(dl_str)
                                            };
                                            actions.save_config = true;
                                        }
                                    },
                                );
                            });
                        }

                        SettingsTab::Appearance => {
                            settings_card(ui, palette, |ui| {
                                ui.strong("Tema");
                                let cols=if ui.available_width()>460.{3}else{2};
                                let tile=((ui.available_width()-8.*(cols-1) as f32)/cols as f32).floor().min(208.);
                                for presets in ThemePreset::all().chunks(cols){
                                    ui.horizontal(|ui|{
                                        ui.spacing_mut().item_spacing.x=8.;
                                        for preset in presets{
                                            let colors=ThemePalette::from_preset(*preset,None,None);
                                            let selected=cfg.appearance.theme_preset==*preset;
                                            let (r,resp)=ui.allocate_exact_size(vec2(tile,72.),Sense::click());
                                            let hover=super::theme::hover(ui,&resp);
                                            let paint=ui.painter();
                                            paint.rect_filled(r,10.,colors.bg_primary);
                                            paint.circle_filled(r.min+vec2(20.,20.),8.,colors.accent);
                                            for i in 0..2{
                                                paint.rect_filled(Rect::from_min_size(r.min+vec2(36.,14.+i as f32*9.),vec2((tile-48.)*(1.-0.45*i as f32),4.)),2.,if i==0{colors.text_primary}else{colors.text_secondary});
                                            }
                                            let label=match preset{ThemePreset::EditorialNoir=>"Noir",ThemePreset::CrimsonStudio=>"Carmesí",ThemePreset::NordicSlate=>"Nórdico",ThemePreset::WarmPaper=>"Claro",ThemePreset::AmoledPitch=>"AMOLED",ThemePreset::SynthDusk=>"Synth"};
                                            paint.text(r.left_bottom()+vec2(11.,-17.),egui::Align2::LEFT_CENTER,label,egui::FontId::proportional(12.5),colors.text_primary);
                                            paint.rect_stroke(r,10.,Stroke::new(if selected{2_f32}else{1_f32},if selected{palette.accent}else{super::theme::mix_color(palette.border_subtle,palette.text_primary,hover)}),egui::StrokeKind::Inside);
                                            if resp.on_hover_text(preset.label()).clicked() {
                                                cfg.appearance.theme_preset = *preset;
                                                actions.save_config = true;
                                            }
                                        }
                                    });
                                    ui.add_space(5.);
                                }
                                ui.add_space(6.);
                                // Stream-Tube signature circular Accent Color swatches
                                setting_row(
                                    ui,
                                    "Color de acento",
                                    "Interruptores, iconos activos, progreso y barra de reproducción",
                                    palette,
                                    true,
                                    |ui| {
                                        ui.horizontal_wrapped(|ui| {
                                            ui.spacing_mut().item_spacing.x = 8.0;
                                            let active_rgb = cfg
                                                .appearance
                                                .custom_accent_rgb
                                                .unwrap_or([255, 0, 51]);
                                            for (name, rgb) in STREAM_ACCENT_SWATCHES {
                                                let col = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
                                                let selected =
                                                    !cfg.appearance.dynamic_accent_from_cover
                                                        && active_rgb == rgb;
                                                let (r, resp) = ui.allocate_exact_size(
                                                    Vec2::splat(26.0),
                                                    Sense::click(),
                                                );
                                                ui.painter().circle_filled(r.center(), 10.5, col);
                                                if selected {
                                                    ui.painter().circle_stroke(
                                                        r.center(),
                                                        12.5,
                                                        Stroke::new(2.0_f32, palette.text_primary),
                                                    );
                                                    ui.painter().text(
                                                        r.center(),
                                                        egui::Align2::CENTER_CENTER,
                                                        "✓",
                                                        egui::FontId::proportional(11.0),
                                                        Color32::WHITE,
                                                    );
                                                }
                                                if resp.on_hover_text(name).clicked() {
                                                    cfg.appearance.dynamic_accent_from_cover =
                                                        false;
                                                    cfg.appearance.custom_accent_rgb = Some(rgb);
                                                    actions.save_config = true;
                                                }
                                            }
                                        });
                                    },
                                );

                                setting_row(
                                    ui,
                                    "Acento dinámico de la carátula",
                                    "Adapta el color de acento según la canción actual",
                                    palette,
                                    true,
                                    |ui| {
                                        if stream_toggle(
                                            ui,
                                            &mut cfg.appearance.dynamic_accent_from_cover,
                                            palette,
                                        ) {
                                            if cfg.appearance.dynamic_accent_from_cover {
                                                cfg.appearance.custom_accent_rgb = None;
                                            }
                                            actions.save_config = true;
                                        }
                                    },
                                );

                                setting_row(
                                    ui,
                                    "Fondo ambiental animado",
                                    "Añade un resplandor suave en la parte superior del lienzo",
                                    palette,
                                    true,
                                    |ui| {
                                        if stream_toggle(
                                            ui,
                                            &mut cfg.appearance.ambient_backdrop,
                                            palette,
                                        ) {
                                            actions.save_config = true;
                                        }
                                    },
                                );

                                setting_row(
                                    ui,
                                    "Visualizador de espectro",
                                    "Barras de frecuencia en tiempo real en Reproduciendo",
                                    palette,
                                    true,
                                    |ui| {
                                        if stream_toggle(
                                            ui,
                                            &mut cfg.appearance.show_visualizer,
                                            palette,
                                        ) {
                                            actions.save_config = true;
                                        }
                                    },
                                );

                                setting_row(
                                    ui,
                                    "Idioma / Language",
                                    "Idioma de navegación y etiquetas",
                                    palette,
                                    true,
                                    |ui| {
                                        let langs: Vec<(AppLanguage, &str)> = AppLanguage::all()
                                            .iter()
                                            .map(|l| (*l, l.label()))
                                            .collect();
                                        if segmented_pill(
                                            ui,
                                            &mut cfg.appearance.language,
                                            &langs,
                                            palette,
                                        ) {
                                            actions.save_config = true;
                                        }
                                    },
                                );

                                setting_row(
                                    ui,
                                    "Tamaño de interfaz",
                                    &format!("Escala actual del {:.0}%", cfg.appearance.ui_scale * 100.0),
                                    palette,
                                    false,
                                    |ui| {
                                        ui.spacing_mut().slider_width = 160.0;
                                        if ui
                                            .add(
                                                Slider::new(
                                                    &mut cfg.appearance.ui_scale,
                                                    0.85..=1.35,
                                                )
                                                .step_by(0.05)
                                                .show_value(false),
                                            )
                                            .changed()
                                        {
                                            actions.save_config = true;
                                        }
                                    },
                                );
                            });
                        }

                        SettingsTab::Playback => {
                            settings_card(ui, palette, |ui| {
                                setting_row(
                                    ui,
                                    "Recordar última canción",
                                    "Restaura tu última pista y posición al abrir",
                                    palette,
                                    true,
                                    |ui| {
                                        if stream_toggle(
                                            ui,
                                            &mut cfg.playback.continue_where_you_left_off,
                                            palette,
                                        ) {
                                            actions.save_config = true;
                                        }
                                    },
                                );
                                setting_row(
                                    ui,
                                    "Iniciar pausado al restaurar",
                                    "No reproduce automáticamente al abrir la app",
                                    palette,
                                    true,
                                    |ui| {
                                        if stream_toggle(
                                            ui,
                                            &mut cfg.playback.continue_where_you_left_off_paused,
                                            palette,
                                        ) {
                                            actions.save_config = true;
                                        }
                                    },
                                );
                                setting_row(
                                    ui,
                                    "Curva de volumen perceptual",
                                    "Ajuste logarítmico más natural al oído humano",
                                    palette,
                                    true,
                                    |ui| {
                                        if stream_toggle(
                                            ui,
                                            &mut cfg.playback.ratio_volume,
                                            palette,
                                        ) {
                                            actions.save_config = true;
                                        }
                                    },
                                );
                                setting_row(
                                    ui,
                                    "Normalización inteligente (RMS)",
                                    "Equilibra el volumen entre canciones",
                                    palette,
                                    true,
                                    |ui| {
                                        if stream_toggle(
                                            ui,
                                            &mut cfg.playback.normalize_volume,
                                            palette,
                                        ) {
                                            actions.save_config = true;
                                            actions.reload_integrations = true;
                                        }
                                    },
                                );
                                setting_row(
                                    ui,
                                    "Saltar silencios prolongados",
                                    "Omite automáticamente silencios largos al inicio o final",
                                    palette,
                                    true,
                                    |ui| {
                                        if stream_toggle(
                                            ui,
                                            &mut cfg.playback.skip_silence,
                                            palette,
                                        ) {
                                            actions.save_config = true;
                                            actions.reload_integrations = true;
                                        }
                                    },
                                );
                                setting_row(
                                    ui,
                                    "Crossfade entre canciones",
                                    &if cfg.playback.crossfade_secs <= 0.05 {
                                        "Desactivado".to_string()
                                    } else {
                                        format!("{:.1} segundos", cfg.playback.crossfade_secs)
                                    },
                                    palette,
                                    true,
                                    |ui| {
                                        ui.spacing_mut().slider_width = 160.0;
                                        if ui
                                            .add(
                                                Slider::new(
                                                    &mut cfg.playback.crossfade_secs,
                                                    0.0..=10.0,
                                                )
                                                .step_by(0.5)
                                                .show_value(false),
                                            )
                                            .changed()
                                        {
                                            actions.save_config = true;
                                            actions.reload_integrations = true;
                                        }
                                    },
                                );
                                setting_row(
                                    ui,
                                    "Precarga sin pausas (Gapless prefetch)",
                                    "Precarga la siguiente pista de la cola para cambio instantáneo",
                                    palette,
                                    true,
                                    |ui| {
                                        if stream_toggle(
                                            ui,
                                            &mut cfg.playback.gapless_prefetch,
                                            palette,
                                        ) {
                                            actions.save_config = true;
                                        }
                                    },
                                );
                                setting_row(
                                    ui,
                                    "SponsorBlock integrado",
                                    "Salta segmentos no musicales, intros y patrocinios",
                                    palette,
                                    true,
                                    |ui| {
                                        if stream_toggle(
                                            ui,
                                            &mut cfg.playback.sponsorblock_enabled,
                                            palette,
                                        ) {
                                            actions.save_config = true;
                                        }
                                    },
                                );
                                setting_row(
                                    ui,
                                    "Letras sincronizadas (LRCLib)",
                                    "Letras estilo karaoke con caché offline automática",
                                    palette,
                                    true,
                                    |ui| {
                                        if stream_toggle(ui, &mut cfg.lyrics.use_lrclib, palette) {
                                            actions.save_config = true;
                                        }
                                    },
                                );
                                setting_row(
                                    ui,
                                    "Mantener pantalla encendida",
                                    "Evita suspensión de pantalla mientras suena música",
                                    palette,
                                    true,
                                    |ui| {
                                        if stream_toggle(
                                            ui,
                                            &mut cfg.playback.keep_screen_awake,
                                            palette,
                                        ) {
                                            actions.save_config = true;
                                        }
                                    },
                                );
                                setting_row(
                                    ui,
                                    "Ocultar contenido explícito",
                                    "Filtra canciones marcadas como explícitas cuando esté disponible",
                                    palette,
                                    false,
                                    |ui| {
                                        if stream_toggle(
                                            ui,
                                            &mut cfg.playback.hide_explicit,
                                            palette,
                                        ) {
                                            actions.save_config = true;
                                        }
                                    },
                                );
                            });
                        }

                        SettingsTab::Integrations => {
                            settings_card(ui, palette, |ui| {
                                setting_row(
                                    ui,
                                    "Controles multimedia del SO",
                                    "Integración con Windows SMTC / Linux MPRIS",
                                    palette,
                                    true,
                                    |ui| {
                                        if stream_toggle(
                                            ui,
                                            &mut cfg.integrations.enhanced_media_service_enabled,
                                            palette,
                                        ) {
                                            actions.save_config = true;
                                        }
                                    },
                                );
                                setting_row(
                                    ui,
                                    "Discord Rich Presence",
                                    "Muestra la canción actual en tu perfil de Discord",
                                    palette,
                                    false,
                                    |ui| {
                                        if stream_toggle(
                                            ui,
                                            &mut cfg.integrations.discord_presence_enabled,
                                            palette,
                                        ) {
                                            actions.save_config = true;
                                            actions.reload_integrations = true;
                                        }
                                    },
                                );
                            });

                            ui.add_space(12.0);
                            settings_card(ui, palette, |ui| {
                                setting_row(
                                    ui,
                                    "Companion Server (API v1 + WebSocket)",
                                    "Control remoto local compatible con clientes ytmdesktop",
                                    palette,
                                    true,
                                    |ui| {
                                        if stream_toggle(
                                            ui,
                                            &mut cfg.integrations.companion_server_enabled,
                                            palette,
                                        ) {
                                            actions.save_config = true;
                                            actions.reload_integrations = true;
                                        }
                                    },
                                );
                                setting_row(
                                    ui,
                                    "Puerto del Companion Server",
                                    "Puerto TCP local (por defecto 9863)",
                                    palette,
                                    true,
                                    |ui| {
                                        if ui
                                            .add(egui::DragValue::new(
                                                &mut cfg.integrations.companion_server_port,
                                            ))
                                            .changed()
                                        {
                                            actions.save_config = true;
                                        }
                                    },
                                );
                                setting_row(
                                    ui,
                                    "Permitir acceso LAN / mDNS",
                                    "Mando móvil por HTTP en la red local. Actívalo solo en redes de confianza.",
                                    palette,
                                    true,
                                    |ui| {
                                        if stream_toggle(
                                            ui,
                                            &mut cfg.integrations.companion_server_allow_lan,
                                            palette,
                                        ) {
                                            actions.save_config = true;
                                            actions.reload_integrations = true;
                                        }
                                    },
                                );
                                setting_row(
                                    ui,
                                    "Permitir nuevas autorizaciones",
                                    "Acepta solicitudes de emparejamiento de nuevos clientes",
                                    palette,
                                    false,
                                    |ui| {
                                        if stream_toggle(
                                            ui,
                                            &mut cfg
                                                .integrations
                                                .companion_server_auth_window_enabled,
                                            palette,
                                        ) {
                                            actions.save_config = true;
                                        }
                                    },
                                );

                                if !cfg.integrations.companion_auth_tokens.is_empty() {
                                    ui.add_space(8.0);
                                    ui.label(
                                        RichText::new("Clientes autorizados:")
                                            .color(palette.text_secondary)
                                            .size(12.0),
                                    );
                                    let mut remove_idx = None;
                                    for (idx, tok) in
                                        cfg.integrations.companion_auth_tokens.iter().enumerate()
                                    {
                                        ui.horizontal(|ui| {
                                            ui.label(format!("{} ({})", tok.app_name, tok.app_id));
                                            if ui.small_button("Revocar").clicked() {
                                                remove_idx = Some(idx);
                                            }
                                        });
                                    }
                                    if let Some(idx) = remove_idx {
                                        cfg.integrations.companion_auth_tokens.remove(idx);
                                        actions.save_config = true;
                                    }
                                }
                            });

                            ui.add_space(12.0);
                            settings_card(ui, palette, |ui| {
                                setting_row(
                                    ui,
                                    "Last.fm Scrobbling",
                                    "Registra tus reproducciones en Last.fm",
                                    palette,
                                    true,
                                    |ui| {
                                        if stream_toggle(
                                            ui,
                                            &mut cfg.integrations.lastfm_enabled,
                                            palette,
                                        ) {
                                            actions.save_config = true;
                                            actions.reload_integrations = true;
                                        }
                                    },
                                );
                                ui.horizontal(|ui| {
                                    ui.label("API Key:");
                                    if ui.text_edit_singleline(&mut cfg.lastfm.api_key).changed() {
                                        actions.save_config = true;
                                    }
                                });
                                ui.horizontal(|ui| {
                                    ui.label("API Secret:");
                                    if ui
                                        .add(
                                            egui::TextEdit::singleline(&mut cfg.lastfm.api_secret)
                                                .password(true),
                                        )
                                        .changed()
                                    {
                                        actions.save_config = true;
                                    }
                                });
                                ui.horizontal(|ui| {
                                    ui.label("Scrobble al (%):");
                                    let mut pct = cfg.lastfm.scrobble_percent as u32;
                                    if ui.add(Slider::new(&mut pct, 50..=100)).changed() {
                                        cfg.lastfm.scrobble_percent = pct as u8;
                                        actions.save_config = true;
                                    }
                                });
                                ui.add_space(4.0);
                                ui.horizontal(|ui| {
                                    if ui_state.lastfm_token_pending.is_none() {
                                        if ui.button("1. Autorizar en Last.fm").clicked() {
                                            actions.lastfm_start_auth = true;
                                        }
                                    } else if ui.button("2. Completar sesión Last.fm").clicked() {
                                        actions.lastfm_complete_auth = true;
                                    }
                                    if cfg.lastfm.session_key.is_some() {
                                        ui.label(
                                            RichText::new("✓ Conectado")
                                                .color(Color32::from_rgb(43, 166, 64)),
                                        );
                                    }
                                });
                                if !ui_state.lastfm_status.is_empty() {
                                    ui.label(
                                        RichText::new(&ui_state.lastfm_status)
                                            .color(palette.text_secondary)
                                            .size(12.0),
                                    );
                                }
                            });

                            ui.add_space(12.0);
                            settings_card(ui, palette, |ui| {
                                setting_row(
                                    ui,
                                    "ListenBrainz Scrobbling",
                                    "Scrobbling abierto con cola offline automática",
                                    palette,
                                    true,
                                    |ui| {
                                        if stream_toggle(
                                            ui,
                                            &mut cfg.listenbrainz.enabled,
                                            palette,
                                        ) {
                                            actions.save_config = true;
                                            actions.reload_integrations = true;
                                        }
                                    },
                                );
                                ui.horizontal(|ui| {
                                    ui.label("Servidor API:");
                                    if ui
                                        .text_edit_singleline(&mut cfg.listenbrainz.server_url)
                                        .changed()
                                    {
                                        actions.save_config = true;
                                    }
                                });
                                ui.horizontal(|ui| {
                                    ui.label("User Token:");
                                    if ui
                                        .add(
                                            egui::TextEdit::singleline(
                                                &mut cfg.listenbrainz.user_token,
                                            )
                                            .password(true),
                                        )
                                        .changed()
                                    {
                                        actions.save_config = true;
                                    }
                                });
                                if ui.button("Aplicar ListenBrainz").clicked() {
                                    actions.save_config = true;
                                    actions.reload_integrations = true;
                                }
                            });
                        }

                        SettingsTab::Shortcuts => {
                            settings_card(ui, palette, |ui| {
                                ui.label(
                                    RichText::new(
                                        "Formato: Ctrl+Shift+Space, Alt+Right, MediaPlayPause (vacío = deshabilitado)",
                                    )
                                    .color(palette.text_secondary)
                                    .size(12.0),
                                );
                                ui.add_space(10.0);
                                let fields = [
                                    ("Play / Pause", &mut cfg.shortcuts.play_pause),
                                    ("Siguiente", &mut cfg.shortcuts.next),
                                    ("Anterior", &mut cfg.shortcuts.previous),
                                    ("Me gusta", &mut cfg.shortcuts.thumbs_up),
                                    ("No me gusta", &mut cfg.shortcuts.thumbs_down),
                                    ("Subir volumen", &mut cfg.shortcuts.volume_up),
                                    ("Bajar volumen", &mut cfg.shortcuts.volume_down),
                                    ("Silenciar", &mut cfg.shortcuts.volume_mute),
                                    ("Aleatorio", &mut cfg.shortcuts.toggle_shuffle),
                                    ("Repetir", &mut cfg.shortcuts.toggle_repeat),
                                ];
                                for (idx, (label, val)) in fields.into_iter().enumerate() {
                                    let last = idx == 9;
                                    setting_row(ui, label, "", palette, !last, |ui| {
                                        ui.add(
                                            egui::TextEdit::singleline(val).desired_width(180.0),
                                        );
                                    });
                                }
                                ui.add_space(10.0);
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("Guardar y aplicar atajos")
                                                .color(Color32::WHITE)
                                                .strong(),
                                        )
                                        .fill(palette.accent)
                                        .corner_radius(CornerRadius::same(16))
                                        .min_size(Vec2::new(0.0, 34.0)),
                                    )
                                    .clicked()
                                {
                                    actions.save_config = true;
                                    actions.reload_hotkeys = true;
                                }
                            });
                        }

                        SettingsTab::Network => {
                            settings_card(ui, palette, |ui| {
                                setting_row(
                                    ui,
                                    "Proxy HTTP / HTTPS / SOCKS5",
                                    "Ej.: http://127.0.0.1:8080 o socks5://127.0.0.1:1080",
                                    palette,
                                    true,
                                    |ui| {
                                        let mut proxy_str =
                                            cfg.network.proxy_url.clone().unwrap_or_default();
                                        if ui
                                            .add(
                                                egui::TextEdit::singleline(&mut proxy_str)
                                                    .hint_text("Sin proxy")
                                                    .desired_width(220.0),
                                            )
                                            .changed()
                                        {
                                            cfg.network.proxy_url = if proxy_str.trim().is_empty() {
                                                None
                                            } else {
                                                Some(proxy_str)
                                            };
                                            actions.save_config = true;
                                        }
                                    },
                                );
                                ui.label(
                                    RichText::new(
                                        "Privacidad: las cookies de YouTube, tokens OAuth y ListenBrainz se cifran en el Administrador de Credenciales de Windows. Sin telemetría ni anuncios.",
                                    )
                                    .color(Color32::from_rgb(43, 166, 64))
                                    .size(12.5),
                                );
                            });
                        }

                        SettingsTab::Account => {
                            if let Some(acc) = ui_state.account_info.clone() {
                                settings_card(ui, palette, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(format!("● Conectado como: {}", acc.name))
                                                .color(Color32::from_rgb(43, 166, 64))
                                                .size(15.0)
                                                .strong(),
                                        );
                                        if let Some(ref h) = acc.handle {
                                            ui.label(
                                                RichText::new(h).color(palette.text_secondary),
                                            );
                                        }
                                    });
                                    if let Some(ref summary) = ui_state.imported_summary {
                                        ui.add_space(4.0);
                                        ui.label(
                                            RichText::new(summary).color(palette.text_secondary),
                                        );
                                    }
                                    ui.add_space(10.0);
                                    ui.horizontal(|ui| {
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("Re-importar biblioteca")
                                                        .color(Color32::WHITE)
                                                        .strong(),
                                                )
                                                .fill(palette.accent)
                                                .corner_radius(CornerRadius::same(16))
                                                .min_size(Vec2::new(0.0, 32.0)),
                                            )
                                            .clicked()
                                        {
                                            actions.verify_and_import_account = true;
                                        }
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("Cerrar sesión")
                                                        .color(palette.text_primary),
                                                )
                                                .fill(palette.bg_elevated)
                                                .corner_radius(CornerRadius::same(16))
                                                .min_size(Vec2::new(0.0, 32.0)),
                                            )
                                            .clicked()
                                        {
                                            ui_state.cookie_draft.clear();
                                            ui_state.account_info = None;
                                            ui_state.imported_summary = None;
                                            ui_state.account_status.clear();
                                            actions.logout = true;
                                        }
                                    });
                                });
                                ui.add_space(12.0);
                            }

                            let already_connected =
                                ui_state.account_info.is_some() || cfg.auth.is_signed_in();
                            settings_card(ui, palette, |ui| {
                                let heading = if already_connected {
                                    "Cambiar cuenta o reconectar con Google"
                                } else {
                                    "Iniciar sesión con tu cuenta de Google"
                                };
                                ui.label(
                                    RichText::new(heading)
                                        .color(palette.text_primary)
                                        .size(15.0)
                                        .strong(),
                                );
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new(
                                        "Se abrirá una ventana del navegador para iniciar sesión en YouTube Music. Tu cuenta, playlists, Me gusta e historial se sincronizarán automáticamente.",
                                    )
                                    .color(palette.text_secondary)
                                    .size(12.5),
                                );
                                ui.add_space(10.0);

                                ui.horizontal(|ui| {
                                    let btn_text = if ui_state.account_importing {
                                        "Esperando inicio de sesión..."
                                    } else if already_connected {
                                        "Reconectar / Cambiar cuenta"
                                    } else {
                                        "Iniciar sesión con Google"
                                    };
                                    let btn_fill = if already_connected {
                                        palette.bg_elevated
                                    } else {
                                        palette.accent
                                    };
                                    if ui
                                        .add_enabled(
                                            !ui_state.account_importing,
                                            egui::Button::new(
                                                RichText::new(btn_text)
                                                    .color(Color32::WHITE)
                                                    .size(13.0)
                                                    .strong(),
                                            )
                                            .fill(btn_fill)
                                            .corner_radius(CornerRadius::same(16))
                                            .min_size(Vec2::new(0.0, 34.0)),
                                        )
                                        .clicked()
                                    {
                                        actions.start_browser_login = true;
                                    }
                                    if ui_state.account_importing {
                                        ui.spinner();
                                    }
                                });

                                if !ui_state.account_status.is_empty() {
                                    ui.add_space(8.0);
                                    ui.label(
                                        RichText::new(&ui_state.account_status)
                                            .color(palette.text_primary),
                                    );
                                }
                            });

                            ui.add_space(12.0);
                            egui::CollapsingHeader::new(
                                "Opciones avanzadas (OAuth Client ID / Cookie manual)",
                            )
                            .default_open(false)
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new("Google OAuth 2.0 + PKCE (opcional):").strong(),
                                );
                                ui.horizontal(|ui| {
                                    ui.label("Client ID:");
                                    if ui
                                        .add(
                                            egui::TextEdit::singleline(
                                                &mut cfg.auth.oauth_client_id,
                                            )
                                            .desired_width(320.0),
                                        )
                                        .changed()
                                    {
                                        actions.save_config = true;
                                    }
                                });
                                ui.horizontal(|ui| {
                                    ui.label("Client Secret:");
                                    if ui
                                        .add(
                                            egui::TextEdit::singleline(
                                                &mut cfg.auth.oauth_client_secret,
                                            )
                                            .password(true)
                                            .desired_width(300.0),
                                        )
                                        .changed()
                                    {
                                        actions.save_config = true;
                                    }
                                });
                                ui.horizontal(|ui| {
                                    if ui
                                        .add_enabled(
                                            !ui_state.account_importing,
                                            egui::Button::new("Conectar por OAuth"),
                                        )
                                        .clicked()
                                    {
                                        actions.start_oauth_web_login = true;
                                    }
                                    if ui.button("Google Cloud Console").clicked() {
                                        actions.open_google_console = true;
                                    }
                                });

                                ui.add_space(8.0);
                                ui.separator();
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new(
                                        "Importación manual (Cookie / Copy as cURL / cookies.txt):",
                                    )
                                    .strong(),
                                );
                                if ui.button("Abrir music.youtube.com").clicked() {
                                    actions.open_ytm_login = true;
                                }
                                ui.add(
                                    egui::TextEdit::multiline(&mut ui_state.cookie_draft)
                                        .desired_rows(3)
                                        .desired_width(500.0)
                                        .hint_text("Copy as cURL / Cookie: ... / cookies.txt"),
                                );
                                if ui
                                    .add_enabled(
                                        !ui_state.account_importing,
                                        egui::Button::new("Importar con Cookie / cURL"),
                                    )
                                    .clicked()
                                {
                                    actions.verify_and_import_account = true;
                                }
                            });
                        }

                        SettingsTab::About => {
                        settings_card(ui,palette,|ui|{ actions.check_updates=crate::updates::panel(ui); });
                            settings_card(ui, palette, |ui| {
                                ui.label(
                                    RichText::new(concat!("YouTube Music Desktop · ",env!("CARGO_PKG_VERSION")))
                                        .color(palette.text_primary)
                                        .size(18.0)
                                        .strong(),
                                );
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new(
                                        "Reproductor de escritorio desarrollado en Rust.",
                                    )
                                    .color(palette.text_secondary)
                                    .size(13.0),
                                );
                                ui.add_space(8.0);
                                ui.label(
                                    RichText::new(
                                        "UI: egui / eframe • Audio: rodio + symphonia • API: InnerTube nativo • SponsorBlock • LRCLib",
                                    )
                                    .color(palette.text_tertiary)
                                    .size(12.0),
                                );
                                ui.add_space(8.0);
                                ui.collapsing("Licencias de tipografías y certificados", |ui| {
                                    ui.label(include_str!("../../../../THIRD-PARTY-NOTICES.txt"));
                                });
                            });
                        }
                    });
            },
        );
    });

    actions
}
