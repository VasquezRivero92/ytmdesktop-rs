use super::*;
use crate::history::{Summary, Track};
use egui::{Align2, FontId, Rect, Sense, Ui};
use std::time::Duration;
use theme::ThemePalette;
use views::stream_chip;

#[derive(Default)]
pub(super) struct Dashboard {
    pub visible: bool,
    pub confirm: bool,
    pub source: u8,
    pub data: Option<Summary>,
    pub days: u32,
    filter: String,
    pending: Option<Instant>,
    rx: Option<oneshot::Receiver<anyhow::Result<Summary>>>,
    message: String,
}
impl Dashboard {
    pub fn refresh(&mut self) {
        let (tx, rx) = oneshot::channel();
        self.rx = Some(rx);
        self.message.clear();
        self.pending = None;
        let days = self.days;
        let filter = self.filter.clone();
        std::thread::spawn(move || {
            let _ = tx.send(crate::history::summary(days, filter));
        });
    }
    pub fn show(
        &mut self,
        ui: &mut Ui,
        p: &ThemePalette,
        tx: &mpsc::UnboundedSender<PlayerCommand>,
    ) {
        if let Some(rx) = self.rx.as_mut() {
            match rx.try_recv() {
                Ok(res) => {
                    self.rx = None;
                    match res {
                        Ok(s) => self.data = Some(s),
                        Err(e) => self.message = e.to_string(),
                    }
                }
                Err(oneshot::error::TryRecvError::Empty) => {
                    ui.ctx().request_repaint_after(Duration::from_millis(50))
                }
                Err(_) => {
                    self.rx = None;
                    self.message = "No se pudo leer el historial".into();
                }
            }
        }
        let mut refresh = false;
        ui.horizontal_wrapped(|ui| {
            for (days, label) in [(7, "7 días"), (30, "30 días"), (90, "90 días"), (0, "Todo")] {
                if stream_chip(ui, label, days == self.days, p).clicked() {
                    self.days = days;
                    self.data = None;
                    refresh = true;
                }
            }
            refresh |= stream_chip(ui, "Actualizar", false, p).clicked();
            if self.rx.is_some() {
                ui.spinner();
            }
        });
        if let Some(time) = self.pending {
            if time.elapsed() >= Duration::from_millis(250) {
                refresh = true;
            } else {
                ui.ctx().request_repaint_after(Duration::from_millis(60));
            }
        }
        if refresh {
            self.refresh();
            ui.ctx().request_repaint();
        }
        if !self.message.is_empty() {
            ui.label(&self.message);
        }
        let Some(s) = &self.data else { return };
        ui.add_space(10.);
        egui::ScrollArea::vertical()
            .id_salt(("stats", self.days))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let metrics = [
                    ("Minutos", s.minutes),
                    ("Reproducciones", s.plays),
                    ("Canciones", s.unique_songs),
                    ("Días activos", s.active_days),
                ];
                let cols = if ui.available_width() < 580. { 2 } else { 4 };
                for row in metrics.chunks(cols) {
                    ui.columns(cols, |uis| {
                        for (col, (label, n)) in uis.iter_mut().zip(row) {
                            let (r, _) = col.allocate_exact_size(
                                Vec2::new(col.available_width(), 76.),
                                Sense::hover(),
                            );
                            col.painter().rect_filled(r, 12., p.bg_surface);
                            col.painter().text(
                                r.left_top() + Vec2::new(12., 9.),
                                Align2::LEFT_TOP,
                                n,
                                FontId::proportional(26.),
                                p.text_primary,
                            );
                            col.painter().text(
                                r.left_bottom() + Vec2::new(12., -10.),
                                Align2::LEFT_BOTTOM,
                                label,
                                FontId::proportional(13.),
                                p.text_secondary,
                            );
                        }
                    });
                }
                ui.add_space(10.);
                if s.days != 0 {
                    ui.label(
                        RichText::new(format!(
                            "{:+} min respecto a los {} días anteriores",
                            i128::from(s.minutes) - i128::from(s.prior_minutes),
                            s.days
                        ))
                        .color(p.text_secondary),
                    );
                }
                if s.plays == 0 {
                    ui.label("Sin escuchas locales en este período. Prueba otro intervalo.");
                    return;
                }
                ui.add_space(8.);
                chart(ui, p, s);
                ui.add_space(10.);
                ui.horizontal_wrapped(|ui| {
                    if !s.songs.is_empty()
                        && stream_chip(ui, "Reproducir mi top", true, p).clicked()
                    {
                        let _ = tx.send(PlayerCommand::PlaySelection(
                            s.songs.iter().map(queue_item).collect(),
                        ));
                    }
                    if stream_chip(ui, "Exportar JSON", false, p).clicked() {
                        self.message = match export(s) {
                            Ok(path) => format!("Guardado en {}", path.display()),
                            Err(e) => e.to_string(),
                        };
                    }
                });
                ui.add_space(10.);
                let tracks = |ui: &mut Ui| {
                    ui.heading("Canciones más escuchadas");
                    for (i, t) in s.songs.iter().enumerate() {
                        if rank(
                            ui,
                            p,
                            i,
                            &format!("{} · {}", t.title, t.artist),
                            t.count,
                            s.songs[0].count,
                            true,
                        )
                        .clicked()
                        {
                            let _ = tx.send(PlayerCommand::PlayVideo {
                                video_id: t.id.clone(),
                                playlist_id: None,
                            });
                        }
                    }
                };
                let artists = |ui: &mut Ui| {
                    ui.heading("Artistas más escuchados");
                    for (i, (name, n)) in s.artists.iter().enumerate() {
                        rank(ui, p, i, name, *n, s.artists[0].1, false);
                    }
                };
                if ui.available_width() > 640. {
                    ui.columns(2, |cols| {
                        tracks(&mut cols[0]);
                        artists(&mut cols[1]);
                    });
                } else {
                    tracks(ui);
                    ui.add_space(12.);
                    artists(ui);
                }
                ui.add_space(12.);
                ui.heading("Escuchado recientemente");
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut self.filter)
                            .hint_text("Buscar canción o artista"),
                    )
                    .changed()
                {
                    self.pending = Some(Instant::now());
                    ui.ctx().request_repaint();
                }
                for (id, name) in &s.recent {
                    if ui.selectable_label(false, name).clicked() {
                        let _ = tx.send(PlayerCommand::PlayVideo {
                            video_id: id.clone(),
                            playlist_id: None,
                        });
                    }
                }
            });
    }
}
fn export(s: &Summary) -> anyhow::Result<std::path::PathBuf> {
    export_to(s, &AppConfig::data_dir().join("resumenes"))
}
fn export_to(s: &Summary, dir: &std::path::Path) -> anyhow::Result<std::path::PathBuf> {
    std::fs::create_dir_all(dir)?;
    let mut file = tempfile::Builder::new()
        .prefix("resumen-")
        .suffix(".json")
        .tempfile_in(dir)?;
    serde_json::to_writer_pretty(&mut file, s)?;
    Ok(file.keep()?.1)
}
fn queue_item(t: &Track) -> ytmd_core::PlayerQueueItem {
    ytmd_core::PlayerQueueItem {
        video_id: t.id.clone(),
        title: t.title.clone(),
        author: t.artist.clone(),
        thumbnails: vec![],
        duration: String::new(),
        duration_seconds: 0,
        selected: false,
        album: None,
        album_id: None,
        channel_id: None,
        counterparts: None,
    }
}
fn rank(
    ui: &mut Ui,
    p: &ThemePalette,
    i: usize,
    name: &str,
    n: u64,
    max: u64,
    play: bool,
) -> egui::Response {
    let (r, hit) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), 36.),
        if play { Sense::click() } else { Sense::hover() },
    );
    let painter = ui.painter();
    painter.rect_filled(
        r,
        8.,
        if hit.hovered() && play {
            p.bg_hover
        } else {
            p.bg_surface
        },
    );
    painter.rect_filled(
        Rect::from_min_size(
            r.left_bottom() - Vec2::new(-6., 3.),
            Vec2::new((r.width() - 12.) * n as f32 / max.max(1) as f32, 2.),
        ),
        1.,
        p.accent,
    );
    painter.text(
        r.left_center() + Vec2::new(9., 0.),
        Align2::LEFT_CENTER,
        i + 1,
        FontId::proportional(13.),
        p.text_secondary,
    );
    painter
        .with_clip_rect(r.shrink2(Vec2::new(34., 0.)).intersect(ui.clip_rect()))
        .text(
            r.left_center() + Vec2::new(34., 0.),
            Align2::LEFT_CENTER,
            name,
            FontId::proportional(14.),
            p.text_primary,
        );
    painter.text(
        r.right_center() - Vec2::new(9., 0.),
        Align2::RIGHT_CENTER,
        n,
        FontId::proportional(13.),
        p.text_primary,
    );
    hit.on_hover_text(name)
}
fn chart(ui: &mut Ui, p: &ThemePalette, s: &Summary) {
    let days = &s.daily;
    if days.is_empty() {
        return;
    }
    ui.strong(format!("Minutos por día  ·  últimos {} días", days.len()));
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 130.), Sense::hover());
    ui.painter().rect_filled(r, 12., p.bg_surface);
    let inner = r.shrink2(Vec2::new(12., 10.));
    if inner.width() < 40. {
        return;
    }
    let w = inner.width() / days.len() as f32;
    let max = days.iter().map(|x| x.1).fold(1., f64::max);
    for (i, (date, value)) in days.iter().enumerate() {
        let cell = Rect::from_min_size(
            inner.min + Vec2::new(w * i as f32, 0.),
            Vec2::new(w, inner.height()),
        );
        let hit = ui.interact(cell, ui.id().with(("day", i)), Sense::hover());
        let h = ((cell.height() - 24.) * (*value / max) as f32).max(2.);
        let bar = Rect::from_center_size(
            cell.center_bottom() - Vec2::new(0., 20. + h / 2.),
            Vec2::new((w * 0.7).min(52.), h),
        );
        ui.painter().rect_filled(
            bar,
            4.,
            if *value == 0. {
                p.border_subtle
            } else if hit.hovered() || *value == max {
                p.accent
            } else {
                p.text_secondary
            },
        );
        if (days.len() == 7 && w > 45.)
            || i == 0
            || i + 1 == days.len()
            || (i % 5 == 0 && w > 12. && i + 5 < days.len())
            || (days.len() == 90 && i % 15 == 0 && w >= 4.)
        {
            let x = cell
                .center()
                .x
                .clamp(inner.left() + 16., inner.right() - 16.);
            ui.painter().text(
                egui::pos2(x, cell.bottom()),
                Align2::CENTER_BOTTOM,
                format!("{}/{}", &date[8..], &date[5..7]),
                FontId::proportional(11.),
                p.text_secondary,
            );
        }
        hit.on_hover_text(format!("{date} · {value:.1} min"));
    }
}

impl YtmdApp {
    pub(super) fn history_page(&mut self, ui: &mut Ui, palette: &ThemePalette) {
        let mut refresh = false;
        let has_cookie = self.local_config.auth.is_signed_in();
        let d = &mut self.extras.dashboard;
        let mut save = false;
        ui.horizontal_wrapped(|ui| {
            if views::stream_chip(ui, "Historial", !d.visible, palette).clicked() {
                d.visible = false;
            }
            if views::stream_chip(ui, "Mi resumen", d.visible, palette).clicked() {
                d.visible = true;
                d.refresh();
            }
            save = ui
                .checkbox(
                    &mut self.local_config.private_listening,
                    "Pausar historial local",
                )
                .changed();
        });
        ui.add_space(8.);
        if d.visible {
            d.show(ui, palette, &self.cmd_tx);
        } else {
            ui.horizontal_wrapped(|ui| {
                if !has_cookie && d.source == 2 {
                    d.source = 0;
                }
                for (id, label) in [(0, "Todo"), (1, "Este equipo"), (2, "YouTube Music")] {
                    if (id != 2 || has_cookie)
                        && views::stream_chip(ui, label, d.source == id, palette).clicked()
                    {
                        d.source = id;
                    }
                }
                if views::stream_chip(ui, "Borrar datos locales", false, palette).clicked() {
                    d.confirm = true;
                }
            });
            if d.confirm {
                ui.label("Se borrarán las escuchas y estadísticas de este equipo. Se conservarán la cola y el historial de YouTube Music.");
                ui.horizontal(|ui|{
                                    if ui.button("Cancelar").clicked(){d.confirm=false;}
                                    if ui.button("Confirmar borrado").clicked(){
                                        match crate::history::clear(){
                                            Ok(())=>{
                                                self.local_history.clear();
                                                *d=Default::default();
                                                let result=std::fs::remove_file(local_history_path());
                                                let message=match result{
                                                    Err(e) if e.kind()!=std::io::ErrorKind::NotFound=>format!("Estadísticas borradas. No se pudo eliminar history.json · {e}"),
                                                    _=>"Historial local borrado".to_owned()
                                                };
                                                self.toast_message=Some((message,Instant::now()));
                                            }
                                            Err(err)=>self.toast_message=Some((err.to_string(),Instant::now()))
                                        }
                                    }
                                });
            }
            render_history(
                ui,
                if d.source == 2 {
                    &[]
                } else {
                    &self.local_history
                },
                if d.source == 1 || !has_cookie {
                    &[]
                } else {
                    &self.views.library_data.history
                },
                has_cookie,
                self.views.library_loading,
                &self.player_state,
                palette,
                &mut self.images,
                &self.cmd_tx,
                &mut refresh,
            );
        }
        if refresh && has_cookie {
            self.request_library();
        }
        if save {
            self.persist_config();
        }
    }
}
#[test]
fn exports_are_separate_and_readable() {
    let temp = tempfile::tempdir().unwrap();
    let s = Summary {
        minutes: 86,
        days: 30,
        ..Default::default()
    };
    let file = export_to(&s, temp.path()).unwrap();
    assert_ne!(file, export_to(&s, temp.path()).unwrap());
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    assert_eq!(json["minutes"], 86);
    assert_eq!(json["days"], 30);
}
