use super::*;
impl YtmdApp {
    pub(super) fn render_command_palette(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.command_palette_open = false;
            return;
        }
        let mut close_after = false;
        let mut trigger_search: Option<String> = None;

        egui::Window::new("Paleta de comandos")
            .collapsible(false)
            .resizable(false)
            .title_bar(false)
            .anchor(egui::Align2::CENTER_TOP, Vec2::new(0.0, 96.0))
            .fixed_size(Vec2::new(460.0, 320.0))
            .frame(
                egui::Frame::window(&ctx.style())
                    .fill(theme::BG_ELEVATED)
                    .stroke(Stroke::new(1.0_f32, theme::BORDER_SUBTLE))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(14.0),
            )
            .show(ctx, |ui| {
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut self.command_palette_query)
                        .hint_text("Escribe un comando o busca en YouTube Music… (Esc para cerrar)")
                        .desired_width(f32::INFINITY),
                );
                resp.request_focus();
                let enter_pressed = ui.input(|i| i.key_pressed(egui::Key::Enter));
                let q = self.command_palette_query.trim().to_ascii_lowercase();

                ui.add_space(8.0);
                ui.separator();
                ui.add_space(6.0);

                #[derive(Clone)]
                enum CmdAction {
                    Nav(NavPage),
                    PlayPause,
                    Next,
                    Prev,
                    Mute,
                    Miniplayer,
                }

                let entries: [(&str, &str, CmdAction); 14] = [
                    ("Ir a Inicio", "home inicio", CmdAction::Nav(NavPage::Home)),
                    (
                        "Ir a Explorar",
                        "explore explorar",
                        CmdAction::Nav(NavPage::Explore),
                    ),
                    (
                        "Ir a Historial",
                        "history historial recientes",
                        CmdAction::Nav(NavPage::History),
                    ),
                    (
                        "Ir a Me gusta",
                        "liked me gusta favoritos",
                        CmdAction::Nav(NavPage::LikedSongs),
                    ),
                    (
                        "Ir a Biblioteca",
                        "library biblioteca",
                        CmdAction::Nav(NavPage::Library),
                    ),
                    (
                        "Ir a Cola de reproducción",
                        "queue cola",
                        CmdAction::Nav(NavPage::Queue),
                    ),
                    (
                        "Ir a Letras",
                        "lyrics letras",
                        CmdAction::Nav(NavPage::Lyrics),
                    ),
                    (
                        "Ir a Ecualizador",
                        "eq equalizer ecualizador",
                        CmdAction::Nav(NavPage::Equalizer),
                    ),
                    (
                        "Ir a Ajustes",
                        "settings ajustes config",
                        CmdAction::Nav(NavPage::Settings),
                    ),
                    (
                        "Reproducir / Pausar",
                        "play pause reproducir pausar",
                        CmdAction::PlayPause,
                    ),
                    ("Siguiente canción", "next siguiente", CmdAction::Next),
                    (
                        "Canción anterior",
                        "prev previous anterior",
                        CmdAction::Prev,
                    ),
                    (
                        "Silenciar / Activar sonido",
                        "mute silenciar volumen",
                        CmdAction::Mute,
                    ),
                    (
                        "Alternar Miniplayer",
                        "miniplayer flotante",
                        CmdAction::Miniplayer,
                    ),
                ];

                let mut first_match: Option<CmdAction> = None;
                let mut selected: Option<CmdAction> = None;

                egui::ScrollArea::vertical()
                    .max_height(230.0)
                    .show(ui, |ui| {
                        if !q.is_empty() {
                            for song in self
                                .local_history
                                .iter()
                                .chain(self.local_liked.iter())
                                .filter(|s| {
                                    format!("{} {}", s.title, s.author)
                                        .to_lowercase()
                                        .contains(&q)
                                })
                                .take(5)
                            {
                                if ui
                                    .selectable_label(
                                        false,
                                        format!("{}   ·   {}", song.title, song.author),
                                    )
                                    .clicked()
                                {
                                    let _ = self.cmd_tx.send(PlayerCommand::PlayVideo {
                                        video_id: song.video_id.clone(),
                                        playlist_id: None,
                                    });
                                    close_after = true;
                                }
                            }
                        }
                        for (label, keywords, action) in entries {
                            if !q.is_empty()
                                && !label.to_ascii_lowercase().contains(&q)
                                && !keywords.contains(&q)
                            {
                                continue;
                            }
                            if first_match.is_none() {
                                first_match = Some(action.clone());
                            }
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(label).color(theme::TEXT_PRIMARY).size(13.5),
                                    )
                                    .fill(Color32::TRANSPARENT)
                                    .min_size(Vec2::new(ui.available_width(), 30.0)),
                                )
                                .clicked()
                            {
                                selected = Some(action);
                            }
                        }

                        if !q.is_empty() {
                            ui.add_space(4.0);
                            let search_label = format!(
                                "Buscar «{}» en YouTube Music",
                                self.command_palette_query.trim()
                            );
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(search_label)
                                            .color(theme::ACCENT_RED)
                                            .size(13.5)
                                            .strong(),
                                    )
                                    .fill(Color32::from_rgba_unmultiplied(230, 68, 62, 18))
                                    .min_size(Vec2::new(ui.available_width(), 32.0)),
                                )
                                .clicked()
                            {
                                trigger_search =
                                    Some(self.command_palette_query.trim().to_string());
                            }
                        }
                    });

                if enter_pressed && selected.is_none() && trigger_search.is_none() {
                    if let Some(act) = first_match {
                        selected = Some(act);
                    } else if !q.is_empty() {
                        trigger_search = Some(self.command_palette_query.trim().to_string());
                    }
                }

                if let Some(action) = selected {
                    match action {
                        CmdAction::Nav(page) => {
                            self.nav = page;
                        }
                        CmdAction::PlayPause => {
                            let _ = self.cmd_tx.send(PlayerCommand::PlayPause);
                        }
                        CmdAction::Next => {
                            let _ = self.cmd_tx.send(PlayerCommand::Next);
                        }
                        CmdAction::Prev => {
                            let _ = self.cmd_tx.send(PlayerCommand::Previous);
                        }
                        CmdAction::Mute => {
                            let _ = self.cmd_tx.send(PlayerCommand::ToggleMute);
                        }
                        CmdAction::Miniplayer => {
                            if self.miniplayer_open {
                                self.exit_miniplayer(ctx);
                            } else {
                                self.enter_miniplayer(ctx);
                            }
                        }
                    }
                    close_after = true;
                }
            });

        if let Some(query) = trigger_search {
            self.views.search_query = query;
            self.nav = NavPage::Search;
            self.request_search();
            close_after = true;
        }
        if close_after {
            self.command_palette_open = false;
            self.command_palette_query.clear();
        }
    }
}
