use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::collections::HashMap;
use tracing::warn;
use ytmd_core::ShortcutsConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyAction {
    PlayPause,
    Next,
    Previous,
    ThumbsUp,
    ThumbsDown,
    VolumeUp,
    VolumeDown,
    VolumeMute,
    ToggleShuffle,
    ToggleRepeat,
}

pub fn parse_hotkey(spec: &str) -> Option<HotKey> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return None;
    }

    let mut mods = Modifiers::empty();
    let mut key_code: Option<Code> = None;

    for part in trimmed.split('+') {
        let p = part.trim().to_ascii_lowercase();
        match p.as_str() {
            "ctrl" | "control" => mods |= Modifiers::CONTROL,
            "shift" => mods |= Modifiers::SHIFT,
            "alt" => mods |= Modifiers::ALT,
            "super" | "meta" | "win" | "cmd" => mods |= Modifiers::SUPER,
            "space" => key_code = Some(Code::Space),
            "enter" | "return" => key_code = Some(Code::Enter),
            "up" | "arrowup" => key_code = Some(Code::ArrowUp),
            "down" | "arrowdown" => key_code = Some(Code::ArrowDown),
            "left" | "arrowleft" => key_code = Some(Code::ArrowLeft),
            "right" | "arrowright" => key_code = Some(Code::ArrowRight),
            "mediaplaypause" => key_code = Some(Code::MediaPlayPause),
            "medianexttrack" | "medianext" => key_code = Some(Code::MediaTrackNext),
            "mediaprevioustrack" | "mediaprev" => key_code = Some(Code::MediaTrackPrevious),
            "mediastop" => key_code = Some(Code::MediaStop),
            "a" => key_code = Some(Code::KeyA),
            "b" => key_code = Some(Code::KeyB),
            "c" => key_code = Some(Code::KeyC),
            "d" => key_code = Some(Code::KeyD),
            "e" => key_code = Some(Code::KeyE),
            "f" => key_code = Some(Code::KeyF),
            "g" => key_code = Some(Code::KeyG),
            "h" => key_code = Some(Code::KeyH),
            "i" => key_code = Some(Code::KeyI),
            "j" => key_code = Some(Code::KeyJ),
            "k" => key_code = Some(Code::KeyK),
            "l" => key_code = Some(Code::KeyL),
            "m" => key_code = Some(Code::KeyM),
            "n" => key_code = Some(Code::KeyN),
            "o" => key_code = Some(Code::KeyO),
            "p" => key_code = Some(Code::KeyP),
            "q" => key_code = Some(Code::KeyQ),
            "r" => key_code = Some(Code::KeyR),
            "s" => key_code = Some(Code::KeyS),
            "t" => key_code = Some(Code::KeyT),
            "u" => key_code = Some(Code::KeyU),
            "v" => key_code = Some(Code::KeyV),
            "w" => key_code = Some(Code::KeyW),
            "x" => key_code = Some(Code::KeyX),
            "y" => key_code = Some(Code::KeyY),
            "z" => key_code = Some(Code::KeyZ),
            _ => {}
        }
    }

    let code = key_code?;
    let m = if mods.is_empty() { None } else { Some(mods) };
    Some(HotKey::new(m, code))
}

pub struct HotkeyManager {
    manager: GlobalHotKeyManager,
    registered: Vec<HotKey>,
    map: HashMap<u32, HotkeyAction>,
}

impl HotkeyManager {
    pub fn new(shortcuts: &ShortcutsConfig) -> anyhow::Result<Self> {
        let manager = GlobalHotKeyManager::new()?;
        let mut this = Self {
            manager,
            registered: Vec::new(),
            map: HashMap::new(),
        };
        this.reload(shortcuts);
        Ok(this)
    }

    pub fn reload(&mut self, shortcuts: &ShortcutsConfig) {
        if !self.registered.is_empty() {
            let _ = self.manager.unregister_all(&self.registered);
            self.registered.clear();
            self.map.clear();
        }

        let bindings = [
            (&shortcuts.play_pause, HotkeyAction::PlayPause),
            (&shortcuts.next, HotkeyAction::Next),
            (&shortcuts.previous, HotkeyAction::Previous),
            (&shortcuts.thumbs_up, HotkeyAction::ThumbsUp),
            (&shortcuts.thumbs_down, HotkeyAction::ThumbsDown),
            (&shortcuts.volume_up, HotkeyAction::VolumeUp),
            (&shortcuts.volume_down, HotkeyAction::VolumeDown),
            (&shortcuts.volume_mute, HotkeyAction::VolumeMute),
            (&shortcuts.toggle_shuffle, HotkeyAction::ToggleShuffle),
            (&shortcuts.toggle_repeat, HotkeyAction::ToggleRepeat),
        ];

        for (spec, action) in bindings {
            if let Some(hk) = parse_hotkey(spec) {
                match self.manager.register(hk) {
                    Ok(_) => {
                        self.map.insert(hk.id(), action);
                        self.registered.push(hk);
                    }
                    Err(e) => {
                        warn!("Failed to register global hotkey '{spec}': {e}");
                    }
                }
            }
        }
    }

    pub fn poll_actions(&self) -> Vec<HotkeyAction> {
        let mut actions = Vec::new();
        while let Ok(ev) = GlobalHotKeyEvent::receiver().try_recv() {
            if ev.state == HotKeyState::Pressed {
                if let Some(action) = self.map.get(&ev.id) {
                    actions.push(*action);
                }
            }
        }
        actions
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_shortcut_strings() {
        assert!(parse_hotkey("Ctrl+Shift+Space").is_some());
        assert!(parse_hotkey("MediaPlayPause").is_some());
        assert!(parse_hotkey("").is_none());
        assert!(parse_hotkey("Ctrl+").is_none());
    }
}
