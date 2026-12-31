use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc as std_mpsc, Arc};
use tokio::sync::mpsc;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use ytmd_core::PlayerCommand;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    Show,
    Hide,
    ToggleMiniplayer,
    OpenMiniplayer,
}

pub struct AppTray {
    _tray: TrayIcon,
    action_rx: std_mpsc::Receiver<TrayAction>,
}

impl AppTray {
    pub fn new(
        icon_png_bytes: &[u8],
        hwnd: Option<isize>,
        window_visible: Arc<AtomicBool>,
        cmd_tx: mpsc::UnboundedSender<PlayerCommand>,
        wake_ui: Arc<dyn Fn() + Send + Sync>,
    ) -> anyhow::Result<Self> {
        let img = image::load_from_memory(icon_png_bytes)?.into_rgba8();
        let (width, height) = img.dimensions();
        let icon = Icon::from_rgba(img.into_raw(), width, height)?;

        let menu = Menu::new();
        let show_item = MenuItem::new("Mostrar / Ocultar", true, None);
        let miniplayer_item = MenuItem::new("Miniplayer", true, None);
        let play_pause_item = MenuItem::new("Reproducir / Pausar", true, None);
        let next_item = MenuItem::new("Siguiente", true, None);
        let prev_item = MenuItem::new("Anterior", true, None);
        let quit_item = MenuItem::new("Salir", true, None);

        let show_id: MenuId = show_item.id().clone();
        let miniplayer_id: MenuId = miniplayer_item.id().clone();
        let play_pause_id: MenuId = play_pause_item.id().clone();
        let next_id: MenuId = next_item.id().clone();
        let prev_id: MenuId = prev_item.id().clone();
        let quit_id: MenuId = quit_item.id().clone();

        menu.append(&show_item)?;
        menu.append(&miniplayer_item)?;
        menu.append(&PredefinedMenuItem::separator())?;
        menu.append(&play_pause_item)?;
        menu.append(&next_item)?;
        menu.append(&prev_item)?;
        menu.append(&PredefinedMenuItem::separator())?;
        menu.append(&quit_item)?;

        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("Youtube Music Desktop")
            .with_icon(icon)
            .build()?;

        let (action_tx, action_rx) = std_mpsc::channel::<TrayAction>();

        let click_visible = window_visible.clone();
        let click_tx = action_tx.clone();
        let click_wake = wake_ui.clone();
        TrayIconEvent::set_event_handler(Some(move |ev: TrayIconEvent| {
            let should_show = matches!(
                ev,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                }
            );
            if should_show {
                click_visible.store(true, Ordering::SeqCst);
                crate::taskbar::show_window(hwnd);
                let _ = click_tx.send(TrayAction::Show);
                click_wake();
            }
        }));

        MenuEvent::set_event_handler(Some(move |ev: MenuEvent| {
            if ev.id == show_id {
                let was_visible = window_visible.load(Ordering::SeqCst);
                let now_visible = !was_visible;
                window_visible.store(now_visible, Ordering::SeqCst);
                if now_visible {
                    crate::taskbar::show_window(hwnd);
                    let _ = action_tx.send(TrayAction::Show);
                } else {
                    let _ = action_tx.send(TrayAction::Hide);
                }
                wake_ui();
            } else if ev.id == miniplayer_id {
                let was_visible = window_visible.load(Ordering::SeqCst);
                if !was_visible {
                    window_visible.store(true, Ordering::SeqCst);
                    crate::taskbar::show_window(hwnd);
                    let _ = action_tx.send(TrayAction::OpenMiniplayer);
                } else {
                    let _ = action_tx.send(TrayAction::ToggleMiniplayer);
                }
                wake_ui();
            } else if ev.id == play_pause_id {
                let _ = cmd_tx.send(PlayerCommand::PlayPause);
                wake_ui();
            } else if ev.id == next_id {
                let _ = cmd_tx.send(PlayerCommand::Next);
                wake_ui();
            } else if ev.id == prev_id {
                let _ = cmd_tx.send(PlayerCommand::Previous);
                wake_ui();
            } else if ev.id == quit_id {
                std::process::exit(0);
            }
        }));

        Ok(Self {
            _tray: tray,
            action_rx,
        })
    }

    pub fn poll_actions(&self) -> Vec<TrayAction> {
        let mut actions = Vec::new();
        while let Ok(action) = self.action_rx.try_recv() {
            actions.push(action);
        }
        actions
    }
}
