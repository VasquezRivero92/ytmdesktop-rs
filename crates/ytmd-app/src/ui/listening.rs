use super::*;

use std::time::Duration;
#[derive(Default)]
pub(super) struct Extras {
    pub wave: Vec<f32>,
    pub changed: Option<Instant>,
    pub hover: Option<Instant>,
    pub inside: bool,
    pub immersive: bool,
    pub dashboard: super::stats::Dashboard,
    pub options: bool,
    style: Option<(u8, bool)>,
    last_page: Option<NavPage>,
    fade: Option<Instant>,
}
impl YtmdApp {
    pub(super) fn toggle_stage(&mut self, ctx: &egui::Context) {
        self.extras.immersive = !self.extras.immersive;
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(
            self.extras.immersive || self.fullscreen,
        ));
    }
    pub(super) fn stage(&mut self, ctx: &egui::Context, p: &theme::ThemePalette) {
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.toggle_stage(ctx);
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(
            if self.player_state.track_state == ytmd_core::VideoState::Playing {
                16
            } else {
                500
            },
        ));
        TopBottomPanel::bottom("stage_controls")
            .frame(egui::Frame::NONE.fill(p.bg_primary))
            .show(ctx, |ui| {
                let mut mini = false;
                let mut video = false;
                render_player_bar(
                    ui,
                    &self.player_state,
                    &self.extras.wave,
                    &self.sponsor_segments,
                    self.ab_repeat,
                    p,
                    &mut self.images,
                    &self.cmd_tx,
                    &mut mini,
                    &mut video,
                );
                if mini || video {
                    self.toggle_stage(ctx);
                    if mini {
                        self.enter_miniplayer(ctx);
                    } else {
                        self.watch_overlay_open = true;
                    }
                }
            });
        CentralPanel::default()
            .frame(egui::Frame::NONE.fill(p.bg_primary).inner_margin(28.))
            .show(ctx, |ui| {
                theme::paint_editorial_backdrop(
                    ui.painter(),
                    ui.max_rect(),
                    p,
                    if self.local_config.reduce_motion {
                        0.
                    } else {
                        ctx.input(|i| i.time)
                    },
                    true,
                );
                if ui
                    .add(
                        egui::Button::new(if theme::display(ctx).english {
                            "Back   Esc"
                        } else {
                            "Volver   Esc"
                        })
                        .fill(p.bg_pill)
                        .corner_radius(15.)
                        .min_size(egui::vec2(104., 30.)),
                    )
                    .clicked()
                {
                    self.toggle_stage(ctx);
                }
                let language = self.local_config.appearance.language;
                studio_views::render_now_playing(
                    ui,
                    &self.player_state,
                    self.synced_lyrics.as_ref(),
                    self.views.lyrics.as_deref(),
                    &if self.local_config.appearance.show_visualizer {
                        self.audio.visualizer_spectrum()
                    } else {
                        Default::default()
                    },
                    &self.sponsor_segments,
                    &mut self.ab_repeat,
                    self.sleep_remaining_secs,
                    &self.downloads,
                    &mut self.local_config,
                    p,
                    &i18n_strings(language),
                    &mut self.images,
                    &self.cmd_tx,
                );
            });
    }
    pub(super) fn apply_style(&mut self, ctx: &egui::Context, p: &mut theme::ThemePalette) {
        let e = &mut self.extras;
        if e.wave.is_empty() {
            e.wave.resize(360, 0.);
        }
        if e.last_page.as_ref() != Some(&self.nav) {
            e.last_page = Some(self.nav.clone());
            e.fade = Some(Instant::now());
        }
        let cfg = &self.local_config;
        if !cfg.reduce_motion
            && cfg.appearance.ambient_backdrop
            && self.player_state.track_state == ytmd_core::VideoState::Playing
        {
            ctx.request_repaint_after(Duration::from_millis(40));
        }
        let style = (cfg.backdrop, cfg.alt_font);
        if e.style != Some(style) {
            theme::apply_fonts(ctx, cfg.alt_font);
            #[cfg(windows)]
            if let Some(hwnd) = self.hwnd {
                #[link(name = "dwmapi")]
                extern "system" {
                    fn DwmSetWindowAttribute(
                        hwnd: isize,
                        attr: u32,
                        data: *const u32,
                        size: u32,
                    ) -> i32;
                }
                let mode = match cfg.backdrop {
                    1 => 2,
                    2 => 3,
                    _ => 1,
                };
                // DWMWA_SYSTEMBACKDROP_TYPE, Windows 11 22H2 and later.
                if unsafe { DwmSetWindowAttribute(hwnd, 38, &mode, 4) } < 0 && cfg.backdrop != 0 {
                    self.toast_message =
                        Some(("El sistema no admite este fondo".into(), Instant::now()));
                    self.local_config.backdrop = 0;
                }
            }
            e.style = Some(style);
        }
        if self.local_config.backdrop != 0 {
            p.bg_primary = p
                .bg_primary
                .gamma_multiply(self.local_config.glass_opacity.unwrap_or(210) as f32 / 255.);
        }
    }
    pub(super) fn fade_page(&self, ui: &mut egui::Ui) {
        if self.local_config.reduce_motion {
            return;
        }
        if let Some(t) = self
            .extras
            .fade
            .into_iter()
            .chain(self.extras.changed)
            .max()
        {
            let f = t.elapsed().as_secs_f32() / 0.22;
            if f < 1. {
                ui.set_opacity(0.45 + 0.55 * f);
                ui.ctx().request_repaint();
            }
        }
    }
    pub(super) fn extras_window(&mut self, ctx: &egui::Context) {
        let mut save = false;
        let e = &mut self.extras;
        egui::Window::new("Reproductor")
            .open(&mut e.options)
            .vscroll(true)
            .resizable(false)
            .show(ctx, |ui| {
                let cfg = &mut self.local_config;
                ui.heading("Sonido");
                save |= ui
                    .checkbox(&mut cfg.smart_mix, "Mezcla automática según el tempo")
                    .changed();
                if cfg.smart_mix {
                    ui.horizontal(|ui| {
                        ui.label("Pulsos");
                        for n in [4, 8, 16] {
                            if ui
                                .selectable_label(cfg.beats() == n, n.to_string())
                                .clicked()
                            {
                                cfg.mix_beats = Some(n);
                                save = true;
                            }
                        }
                    });
                    let bpm = self.audio.tempo();
                    if let Some((tempo, secs)) =
                        bpm.and_then(|b| AppConfig::mix_duration(cfg.beats(), b).map(|s| (b, s)))
                    {
                        ui.label(format!(
                            "{tempo:.0} BPM estimados  ·  Fundido de {secs:.1} s"
                        ));
                    } else {
                        ui.label(format!(
                            "Sin tempo fiable  ·  Fundido de {:.1} s",
                            cfg.playback.crossfade_secs
                        ));
                    }
                }
                ui.label("El ecualizador guarda un perfil por salida de audio.");
                ui.separator();
                ui.heading("Aspecto");
                save |= ui
                    .checkbox(&mut cfg.reduce_motion, "Reducir movimiento")
                    .changed();
                save |= ui
                    .checkbox(&mut cfg.hide_featured, "Ocultar selección destacada")
                    .changed();
                save |= ui
                    .checkbox(
                        &mut cfg.hide_home_shortcuts,
                        "Ocultar accesos rápidos de Inicio",
                    )
                    .changed();
                if !cfg.hide_home_shortcuts {
                    save |= ui
                        .checkbox(
                            &mut cfg.home_favorites,
                            "Mostrar favoritos en lugar de recientes",
                        )
                        .changed();
                }
                save |= ui
                    .checkbox(
                        &mut cfg.hover_queue,
                        "Mostrar cola al pasar sobre el minirreproductor",
                    )
                    .changed();
                save |= ui
                    .checkbox(&mut cfg.appearance.ambient_backdrop, "Fondo animado")
                    .changed();
                save |= ui
                    .checkbox(
                        &mut cfg.appearance.dynamic_accent_from_cover,
                        "Color de la portada",
                    )
                    .changed();
                ui.horizontal(|ui| {
                    save |= ui
                        .selectable_value(&mut cfg.alt_font, false, "Work Sans")
                        .changed();
                    save |= ui
                        .selectable_value(&mut cfg.alt_font, true, "Open Sans")
                        .changed();
                });
                #[cfg(windows)]
                ui.horizontal(|ui| {
                    for (i, label) in ["Sólido", "Mica", "Acrílico"].iter().enumerate() {
                        save |= ui
                            .selectable_value(&mut cfg.backdrop, i as u8, *label)
                            .changed();
                    }
                });
                if cfg.backdrop != 0 {
                    let r = ui.add(
                        egui::Slider::new(cfg.glass_opacity.get_or_insert(210), 120..=255)
                            .text("Opacidad"),
                    );
                    save |= r.drag_stopped() || r.changed() && !r.dragged();
                }
                ui.separator();
                save |= ui
                    .checkbox(
                        &mut cfg.private_listening,
                        "Pausar historial local y estadísticas",
                    )
                    .changed();
                ui.label("F10   Vista inmersiva     ·     Ctrl+K   Buscar y ejecutar");
            });
        if save {
            self.persist_config();
        }
    }
}
