use super::{
    icons,
    sidebar::NavPage,
    theme::{self, ThemePalette},
};
use egui::{Key, RichText, Ui, Vec2};
use ytmd_core::{PlayerCommand as Cmd, PlayerCommandSender, PlayerState, VideoState};

#[allow(clippy::too_many_arguments)]
pub fn header(
    ui: &mut Ui,
    p: &ThemePalette,
    nav: &mut NavPage,
    query: &mut String,
    search: &mut bool,
    back: &mut bool,
    mini: &mut bool,
    refresh: &mut bool,
) {
    let en = theme::display(ui.ctx()).english;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.;
        let w = ui.available_width();
        *back = icons::icon_button(
            ui,
            30.,
            p.text_secondary,
            p.text_primary,
            if en { "Back" } else { "Volver" },
            icons::draw_back,
        )
        .clicked();
        if w > 565. {
            if icons::draw_stream_music_logo(ui, p.accent).clicked() {
                *nav = NavPage::Home;
            }
            *refresh = icons::icon_button(
                ui,
                30.,
                p.text_secondary,
                p.text_primary,
                if en { "Refresh" } else { "Actualizar" },
                icons::draw_refresh,
            )
            .clicked();
        }
        let width = (ui.available_width() - 116.).max(26.);
        let edit = ui.add(
            egui::TextEdit::singleline(query)
                .desired_width(width)
                .margin(egui::Margin::symmetric(8, 7))
                .hint_text(if en { "Search music" } else { "Buscar música" }),
        );
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        *search = (icons::icon_button(
            ui,
            30.,
            p.text_primary,
            p.accent,
            if en { "Search" } else { "Buscar" },
            icons::draw_search,
        )
        .clicked()
            || enter)
            && !query.trim().is_empty();
        *mini = icons::icon_button(
            ui,
            30.,
            p.text_secondary,
            p.text_primary,
            "Miniplayer",
            icons::draw_miniplayer,
        )
        .clicked();
        if icons::icon_button(
            ui,
            30.,
            p.text_secondary,
            p.text_primary,
            if en { "Settings" } else { "Ajustes" },
            icons::draw_settings,
        )
        .clicked()
        {
            *nav = NavPage::Settings;
        }
    });
}

pub fn dock(
    ui: &mut Ui,
    p: &ThemePalette,
    state: &PlayerState,
    tx: &PlayerCommandSender,
    mini: &mut bool,
    video: &mut bool,
) {
    let en = theme::display(ui.ctx()).english;
    egui::Frame::new()
        .fill(p.bg_dock)
        .inner_margin(egui::Margin::symmetric(9, 8))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.;
                let w = ui.available_width();
                if icons::icon_button(
                    ui,
                    30.,
                    p.text_secondary,
                    p.text_primary,
                    if en { "Previous" } else { "Anterior" },
                    icons::draw_prev,
                )
                .clicked()
                {
                    let _ = tx.send(Cmd::Previous);
                }
                let (r, hit) = ui.allocate_exact_size(Vec2::splat(38.), egui::Sense::click());
                ui.painter().circle_filled(r.center(), 18., p.accent);
                if state.track_state == VideoState::Playing {
                    icons::draw_pause(ui.painter(), r, theme::ink(p.accent));
                } else {
                    icons::draw_play(ui.painter(), r, theme::ink(p.accent));
                }
                if hit.clicked() {
                    let _ = tx.send(Cmd::PlayPause);
                }
                if icons::icon_button(
                    ui,
                    30.,
                    p.text_secondary,
                    p.text_primary,
                    if en { "Next" } else { "Siguiente" },
                    icons::draw_next,
                )
                .clicked()
                {
                    let _ = tx.send(Cmd::Next);
                }
                let width = (ui.available_width() - if w > 480. { 150. } else { 37. }).max(54.);
                ui.vertical(|ui| {
                    ui.set_width(width);
                    if let Some(v) = &state.video_details {
                        ui.add(
                            egui::Label::new(RichText::new(&v.title).size(13.5).strong())
                                .truncate(),
                        );
                        ui.add(
                            egui::Label::new(
                                RichText::new(&v.author).size(12.).color(p.text_secondary),
                            )
                            .truncate(),
                        );
                    } else {
                        ui.label("YouTube Music");
                    }
                });
                if w > 480. {
                    ui.spacing_mut().slider_width = 98.;
                    let mut vol = state.volume;
                    if ui
                        .add(egui::Slider::new(&mut vol, 0..=100).show_value(false))
                        .changed()
                    {
                        let _ = tx.send(Cmd::SetVolume(vol));
                    }
                }
                ui.menu_button("•••", |ui| {
                    if w <= 480. {
                        let mut vol = state.volume;
                        if ui.add(egui::Slider::new(&mut vol, 0..=100)).changed() {
                            let _ = tx.send(Cmd::SetVolume(vol));
                        }
                    }
                    for (caption, cmd) in [
                        (
                            if en {
                                "Mute / unmute"
                            } else {
                                "Alternar silencio"
                            },
                            Cmd::ToggleMute,
                        ),
                        (if en { "Shuffle" } else { "Aleatorio" }, Cmd::ToggleShuffle),
                        (if en { "Repeat" } else { "Repetir" }, Cmd::CycleRepeat),
                        (if en { "Like" } else { "Me gusta" }, Cmd::ToggleLike),
                        (
                            if en { "Dislike" } else { "No me gusta" },
                            Cmd::ToggleDislike,
                        ),
                    ] {
                        if ui.button(caption).clicked() {
                            let _ = tx.send(cmd);
                            ui.close_kind(egui::UiKind::Menu);
                        }
                    }
                    if ui.button("Video").clicked() {
                        *video = !*video;
                        ui.close_kind(egui::UiKind::Menu);
                    }
                    if ui.button("Miniplayer").clicked() {
                        *mini = true;
                        ui.close_kind(egui::UiKind::Menu);
                    }
                });
            });
        });
}
