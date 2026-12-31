use crate::ui::theme::{ACCENT_RED, BG_ELEVATED, TEXT_PRIMARY, TEXT_SECONDARY};
use egui::{Color32, Context, RichText};
use ytmd_core::PendingAuthRequest;

pub fn render_auth_modal(ctx: &Context, pending: &mut Option<PendingAuthRequest>) {
    let Some(req) = pending.as_ref() else {
        return;
    };

    let mut decision: Option<bool> = None;

    egui::Window::new("Autorización Companion Server")
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .frame(egui::Frame::window(&ctx.style()).fill(BG_ELEVATED))
        .show(ctx, |ui| {
            ui.set_width(340.0);
            ui.label(
                RichText::new(format!(
                    "La aplicación \"{}\" solicita acceso remoto al reproductor.",
                    req.app_name
                ))
                .color(TEXT_PRIMARY)
                .size(14.0),
            );
            ui.add_space(10.0);
            ui.label(
                RichText::new("Código de verificación:")
                    .color(TEXT_SECONDARY)
                    .size(12.5),
            );
            ui.label(
                RichText::new(&req.code)
                    .color(ACCENT_RED)
                    .size(28.0)
                    .strong(),
            );
            ui.add_space(14.0);

            ui.horizontal(|ui| {
                if ui
                    .add(
                        egui::Button::new(RichText::new("Autorizar").color(Color32::WHITE))
                            .fill(ACCENT_RED),
                    )
                    .clicked()
                {
                    decision = Some(true);
                }
                if ui.button("Denegar").clicked() {
                    decision = Some(false);
                }
            });
        });

    if let Some(approved) = decision {
        if let Some(req) = pending.take() {
            let _ = req.respond_to.send(approved);
        }
    }
}
