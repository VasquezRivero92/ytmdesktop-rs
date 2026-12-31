use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, Ordering};
use std::sync::Arc;
use tokio::sync::mpsc;
use ytmd_core::PlayerCommand;

/// Hints the OS to trim inactive working-set pages when the window is hidden to the tray.
pub fn trim_working_set() {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

const ICON_SIZE: usize = 24;

pub(crate) const RESIZE_NORMAL: u8 = 0;
pub(crate) const RESIZE_MINI_FIXED: u8 = 1;
pub(crate) const RESIZE_MINI_VERTICAL_ONLY: u8 = 2;

pub(crate) fn map_miniplayer_nchittest(mode: u8, hit: isize) -> isize {
    const HTLEFT: isize = 10;
    const HTRIGHT: isize = 11;
    const HTTOP: isize = 12;
    const HTTOPLEFT: isize = 13;
    const HTTOPRIGHT: isize = 14;
    const HTBOTTOM: isize = 15;
    const HTBOTTOMLEFT: isize = 16;
    const HTBOTTOMRIGHT: isize = 17;
    const HTBORDER: isize = 18;

    match mode {
        RESIZE_MINI_FIXED => match hit {
            HTLEFT | HTRIGHT | HTTOP | HTTOPLEFT | HTTOPRIGHT | HTBOTTOM | HTBOTTOMLEFT
            | HTBOTTOMRIGHT => HTBORDER,
            _ => hit,
        },
        RESIZE_MINI_VERTICAL_ONLY => match hit {
            HTLEFT | HTRIGHT => HTBORDER,
            HTTOPLEFT | HTTOPRIGHT => HTTOP,
            HTBOTTOMLEFT | HTBOTTOMRIGHT => HTBOTTOM,
            _ => hit,
        },
        _ => hit,
    }
}

pub(crate) fn compute_bottom_right_pos(
    work_left: i32,
    work_top: i32,
    work_right: i32,
    work_bottom: i32,
    win_w: i32,
    win_h: i32,
    margin: i32,
) -> (i32, i32) {
    let x = (work_right - win_w - margin).max(work_left);
    let y = (work_bottom - win_h - margin).max(work_top);
    (x, y)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn clamp_pos_to_work_area(
    x: i32,
    y: i32,
    work_left: i32,
    work_top: i32,
    work_right: i32,
    work_bottom: i32,
    win_w: i32,
    win_h: i32,
    margin: i32,
) -> (i32, i32) {
    let max_x = (work_right - win_w - margin).max(work_left);
    let max_y = (work_bottom - win_h - margin).max(work_top);
    (x.clamp(work_left, max_x), y.clamp(work_top, max_y))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IconKind {
    Previous,
    Play,
    Pause,
    Next,
}

fn set_px(rgba: &mut [u8], x: i32, y: i32) {
    if x >= 0 && y >= 0 && (x as usize) < ICON_SIZE && (y as usize) < ICON_SIZE {
        let idx = ((y as usize) * ICON_SIZE + (x as usize)) * 4;
        rgba[idx] = 255;
        rgba[idx + 1] = 255;
        rgba[idx + 2] = 255;
        rgba[idx + 3] = 255;
    }
}

fn fill_rect(rgba: &mut [u8], x0: i32, y0: i32, x1: i32, y1: i32) {
    for y in y0..=y1 {
        for x in x0..=x1 {
            set_px(rgba, x, y);
        }
    }
}

/// Renders a crisp white 24x24 RGBA icon for Windows taskbar thumbnail buttons.
fn render_icon_rgba(kind: IconKind) -> Vec<u8> {
    let mut rgba = vec![0u8; ICON_SIZE * ICON_SIZE * 4];

    match kind {
        IconKind::Play => {
            // Right-pointing triangle centered in 24x24: x from 7..=17, y from 5..=18
            for y in 5..=18 {
                let dist = (y as f32 - 11.5).abs();
                let half_h = 6.5;
                let width = ((1.0 - dist / half_h) * 10.0).round() as i32;
                for dx in 0..=width.max(0) {
                    set_px(&mut rgba, 7 + dx, y);
                }
            }
        }
        IconKind::Pause => {
            // Two vertical bars
            fill_rect(&mut rgba, 6, 5, 9, 18);
            fill_rect(&mut rgba, 14, 5, 17, 18);
        }
        IconKind::Previous => {
            // Left bar + left-pointing triangle
            fill_rect(&mut rgba, 5, 5, 7, 18);
            for y in 5..=18 {
                let dist = (y as f32 - 11.5).abs();
                let half_h = 6.5;
                let width = ((1.0 - dist / half_h) * 8.0).round() as i32;
                for dx in 0..=width.max(0) {
                    set_px(&mut rgba, 18 - dx, y);
                }
            }
        }
        IconKind::Next => {
            // Right-pointing triangle + right bar
            for y in 5..=18 {
                let dist = (y as f32 - 11.5).abs();
                let half_h = 6.5;
                let width = ((1.0 - dist / half_h) * 8.0).round() as i32;
                for dx in 0..=width.max(0) {
                    set_px(&mut rgba, 5 + dx, y);
                }
            }
            fill_rect(&mut rgba, 16, 5, 18, 18);
        }
    }

    rgba
}

#[cfg(windows)]
mod imp {
    use super::*;
    use anyhow::{anyhow, Context};
    use std::ffi::c_void;
    use tracing::warn;
    use windows::core::w;
    use windows::Win32::Foundation::{
        CloseHandle, GetLastError, BOOL, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, LRESULT, RECT,
        RPC_E_CHANGED_MODE, WPARAM,
    };
    use windows::Win32::Graphics::Gdi::{
        CreateBitmap, CreateDIBSection, DeleteObject, GetMonitorInfoW, MonitorFromWindow,
        BITMAPINFO, BITMAPV5HEADER, BI_BITFIELDS, DIB_RGB_COLORS, HBITMAP, MONITORINFO,
        MONITOR_DEFAULTTONEAREST,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::UI::Shell::{
        DefSubclassProc, ITaskbarList3, RemoveWindowSubclass, SetWindowSubclass, TaskbarList,
        THBF_ENABLED, THBN_CLICKED, THB_FLAGS, THB_ICON, THB_TOOLTIP, THUMBBUTTON,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateIconIndirect, DestroyIcon, EnumWindows, GetClientRect, GetWindowLongW, GetWindowRect,
        GetWindowTextW, IsIconic, IsWindowVisible, IsZoomed, RegisterWindowMessageW,
        SetForegroundWindow, SetWindowLongW, SetWindowPos, ShowWindow, GWL_STYLE, HICON,
        HWND_NOTOPMOST, HWND_TOPMOST, ICONINFO, MINMAXINFO, SC_MAXIMIZE, SC_SIZE, SWP_FRAMECHANGED,
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, SW_MAXIMIZE,
        SW_RESTORE, SW_SHOW, WM_COMMAND, WM_GETMINMAXINFO, WM_NCDESTROY, WM_NCHITTEST,
        WM_SYSCOMMAND, WS_MAXIMIZEBOX, WS_THICKFRAME,
    };

    static MINIPLAYER_RESIZE_MODE: AtomicU8 = AtomicU8::new(RESIZE_NORMAL);
    static LOCKED_OUTER_WIDTH: AtomicI32 = AtomicI32::new(0);
    static MIN_OUTER_HEIGHT: AtomicI32 = AtomicI32::new(0);

    fn set_window_resize_style(hwnd: HWND, allow_resize_border: bool, allow_maximize: bool) {
        unsafe {
            let mut style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
            if allow_resize_border {
                style |= WS_THICKFRAME.0;
            } else {
                style &= !WS_THICKFRAME.0;
            }
            if allow_maximize {
                style |= WS_MAXIMIZEBOX.0;
            } else {
                style &= !WS_MAXIMIZEBOX.0;
            }
            SetWindowLongW(hwnd, GWL_STYLE, style as i32);
            let _ = SetWindowPos(
                hwnd,
                HWND::default(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }

    const BTN_PREV: u32 = 1001;
    const BTN_PLAY_PAUSE: u32 = 1002;
    const BTN_NEXT: u32 = 1003;
    const SUBCLASS_ID: usize = 0x5954_4D44;

    struct SubclassState {
        cmd_tx: mpsc::UnboundedSender<PlayerCommand>,
        wm_taskbar_created: u32,
        needs_readd: Arc<AtomicBool>,
        wake_ui: Arc<dyn Fn() + Send + Sync>,
    }

    pub struct TaskbarControls {
        hwnd: HWND,
        taskbar: ITaskbarList3,
        prev_icon: HICON,
        play_icon: HICON,
        pause_icon: HICON,
        next_icon: HICON,
        needs_readd: Arc<AtomicBool>,
        last_is_playing: Option<bool>,
    }

    impl TaskbarControls {
        pub fn new(
            hwnd_raw: Option<isize>,
            cmd_tx: mpsc::UnboundedSender<PlayerCommand>,
            wake_ui: Arc<dyn Fn() + Send + Sync>,
        ) -> anyhow::Result<Self> {
            let raw = hwnd_raw
                .filter(|&h| h != 0)
                .ok_or_else(|| anyhow!("Missing HWND"))?;
            let hwnd = HWND(raw as *mut c_void);

            unsafe {
                let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                if hr.is_err() && hr != RPC_E_CHANGED_MODE {
                    hr.ok().context("CoInitializeEx failed")?;
                }
            }

            let taskbar: ITaskbarList3 =
                unsafe { CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER) }
                    .context("Failed to create TaskbarList COM instance")?;
            unsafe { taskbar.HrInit() }.context("ITaskbarList3::HrInit failed")?;

            let prev_icon = create_icon_from_rgba(
                ICON_SIZE as i32,
                ICON_SIZE as i32,
                &render_icon_rgba(IconKind::Previous),
            )?;
            let play_icon = create_icon_from_rgba(
                ICON_SIZE as i32,
                ICON_SIZE as i32,
                &render_icon_rgba(IconKind::Play),
            )?;
            let pause_icon = create_icon_from_rgba(
                ICON_SIZE as i32,
                ICON_SIZE as i32,
                &render_icon_rgba(IconKind::Pause),
            )?;
            let next_icon = create_icon_from_rgba(
                ICON_SIZE as i32,
                ICON_SIZE as i32,
                &render_icon_rgba(IconKind::Next),
            )?;

            let needs_readd = Arc::new(AtomicBool::new(false));
            let wm_taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarButtonCreated")) };

            let state = Box::new(SubclassState {
                cmd_tx,
                wm_taskbar_created,
                needs_readd: needs_readd.clone(),
                wake_ui,
            });
            let state_ptr = Box::into_raw(state);

            let subclass_ok = unsafe {
                SetWindowSubclass(
                    hwnd,
                    Some(taskbar_subclass_proc),
                    SUBCLASS_ID,
                    state_ptr as usize,
                )
            };
            if !subclass_ok.as_bool() {
                unsafe {
                    drop(Box::from_raw(state_ptr));
                    let _ = DestroyIcon(prev_icon);
                    let _ = DestroyIcon(play_icon);
                    let _ = DestroyIcon(pause_icon);
                    let _ = DestroyIcon(next_icon);
                }
                return Err(anyhow!("SetWindowSubclass failed"));
            }

            let mut ctrl = Self {
                hwnd,
                taskbar,
                prev_icon,
                play_icon,
                pause_icon,
                next_icon,
                needs_readd,
                last_is_playing: None,
            };

            if let Err(e) = ctrl.add_buttons(false) {
                warn!("Initial ThumbBarAddButtons deferred until TaskbarButtonCreated: {e}");
                ctrl.needs_readd.store(true, Ordering::SeqCst);
            } else {
                ctrl.last_is_playing = Some(false);
            }

            Ok(ctrl)
        }

        fn make_button(id: u32, icon: HICON, tooltip: &str) -> THUMBBUTTON {
            let mut btn = THUMBBUTTON {
                dwMask: THB_ICON | THB_TOOLTIP | THB_FLAGS,
                iId: id,
                hIcon: icon,
                dwFlags: THBF_ENABLED,
                ..Default::default()
            };
            let wide: Vec<u16> = tooltip.encode_utf16().collect();
            let max_len = btn.szTip.len().saturating_sub(1);
            let copy_len = wide.len().min(max_len);
            btn.szTip[..copy_len].copy_from_slice(&wide[..copy_len]);
            btn.szTip[copy_len] = 0;
            btn
        }

        fn add_buttons(&self, is_playing: bool) -> anyhow::Result<()> {
            let (pp_icon, pp_tip) = if is_playing {
                (self.pause_icon, "Pausar")
            } else {
                (self.play_icon, "Reproducir")
            };
            let buttons = [
                Self::make_button(BTN_PREV, self.prev_icon, "Anterior"),
                Self::make_button(BTN_PLAY_PAUSE, pp_icon, pp_tip),
                Self::make_button(BTN_NEXT, self.next_icon, "Siguiente"),
            ];
            unsafe { self.taskbar.ThumbBarAddButtons(self.hwnd, &buttons) }
                .context("ThumbBarAddButtons failed")
        }

        pub fn mark_needs_readd(&self) {
            self.needs_readd.store(true, Ordering::SeqCst);
        }

        pub fn update(&mut self, is_playing: bool) {
            if self.needs_readd.swap(false, Ordering::SeqCst) {
                if self.add_buttons(is_playing).is_ok() {
                    self.last_is_playing = Some(is_playing);
                    return;
                }
                self.last_is_playing = None;
            }

            if self.last_is_playing != Some(is_playing) {
                let (pp_icon, pp_tip) = if is_playing {
                    (self.pause_icon, "Pausar")
                } else {
                    (self.play_icon, "Reproducir")
                };
                let btn = Self::make_button(BTN_PLAY_PAUSE, pp_icon, pp_tip);
                if unsafe { self.taskbar.ThumbBarUpdateButtons(self.hwnd, &[btn]) }.is_ok() {
                    self.last_is_playing = Some(is_playing);
                }
            }
        }
    }

    impl Drop for TaskbarControls {
        fn drop(&mut self) {
            unsafe {
                let _ = DestroyIcon(self.prev_icon);
                let _ = DestroyIcon(self.play_icon);
                let _ = DestroyIcon(self.pause_icon);
                let _ = DestroyIcon(self.next_icon);
            }
        }
    }

    unsafe extern "system" fn taskbar_subclass_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _uid: usize,
        dwrefdata: usize,
    ) -> LRESULT {
        let state = &*(dwrefdata as *const SubclassState);
        if msg == WM_COMMAND {
            let hi = ((wparam.0 >> 16) & 0xFFFF) as u32;
            let lo = (wparam.0 & 0xFFFF) as u32;
            if hi == THBN_CLICKED {
                match lo {
                    BTN_PREV => {
                        let _ = state.cmd_tx.send(PlayerCommand::Previous);
                        (state.wake_ui)();
                        return LRESULT(0);
                    }
                    BTN_PLAY_PAUSE => {
                        let _ = state.cmd_tx.send(PlayerCommand::PlayPause);
                        (state.wake_ui)();
                        return LRESULT(0);
                    }
                    BTN_NEXT => {
                        let _ = state.cmd_tx.send(PlayerCommand::Next);
                        (state.wake_ui)();
                        return LRESULT(0);
                    }
                    _ => {}
                }
            }
        } else if msg == WM_NCHITTEST {
            let mode = MINIPLAYER_RESIZE_MODE.load(Ordering::Relaxed);
            let hit = DefSubclassProc(hwnd, msg, wparam, lparam);
            if mode != RESIZE_NORMAL {
                return LRESULT(map_miniplayer_nchittest(mode, hit.0));
            }
            return hit;
        } else if msg == WM_GETMINMAXINFO {
            let res = DefSubclassProc(hwnd, msg, wparam, lparam);
            let mode = MINIPLAYER_RESIZE_MODE.load(Ordering::Relaxed);
            if mode != RESIZE_NORMAL && lparam.0 != 0 {
                let locked_w = LOCKED_OUTER_WIDTH.load(Ordering::Relaxed);
                let min_h = MIN_OUTER_HEIGHT.load(Ordering::Relaxed);
                if locked_w > 0 && min_h > 0 {
                    let mmi = &mut *(lparam.0 as *mut MINMAXINFO);
                    mmi.ptMinTrackSize.x = locked_w;
                    mmi.ptMaxTrackSize.x = locked_w;
                    mmi.ptMinTrackSize.y = min_h;
                    if mode == RESIZE_MINI_FIXED {
                        mmi.ptMaxTrackSize.y = min_h;
                    }
                }
            }
            return res;
        } else if msg == WM_SYSCOMMAND {
            let mode = MINIPLAYER_RESIZE_MODE.load(Ordering::Relaxed);
            if mode != RESIZE_NORMAL {
                let cmd = (wparam.0 as u32) & 0xFFF0;
                if cmd == SC_MAXIMIZE || (mode == RESIZE_MINI_FIXED && cmd == SC_SIZE) {
                    return LRESULT(0);
                }
            }
        } else if state.wm_taskbar_created != 0 && msg == state.wm_taskbar_created {
            state.needs_readd.store(true, Ordering::SeqCst);
            (state.wake_ui)();
        } else if msg == WM_NCDESTROY {
            let _ = RemoveWindowSubclass(hwnd, Some(taskbar_subclass_proc), SUBCLASS_ID);
            let res = DefSubclassProc(hwnd, msg, wparam, lparam);
            drop(Box::from_raw(dwrefdata as *mut SubclassState));
            return res;
        }
        DefSubclassProc(hwnd, msg, wparam, lparam)
    }

    fn create_icon_from_rgba(width: i32, height: i32, rgba: &[u8]) -> anyhow::Result<HICON> {
        let bi = BITMAPV5HEADER {
            bV5Size: std::mem::size_of::<BITMAPV5HEADER>() as u32,
            bV5Width: width,
            bV5Height: -height, // top-down DIB
            bV5Planes: 1,
            bV5BitCount: 32,
            bV5Compression: BI_BITFIELDS,
            bV5RedMask: 0x00FF_0000,
            bV5GreenMask: 0x0000_FF00,
            bV5BlueMask: 0x0000_00FF,
            bV5AlphaMask: 0xFF00_0000,
            ..Default::default()
        };

        let mut bits: *mut c_void = std::ptr::null_mut();
        let hbm_color: HBITMAP = unsafe {
            CreateDIBSection(
                None,
                &bi as *const BITMAPV5HEADER as *const BITMAPINFO,
                DIB_RGB_COLORS,
                &mut bits,
                None,
                0,
            )
        }
        .context("CreateDIBSection failed")?;

        if bits.is_null() {
            unsafe {
                let _ = DeleteObject(hbm_color);
            }
            return Err(anyhow!("CreateDIBSection returned null pixel buffer"));
        }

        let pixel_count = (width as usize) * (height as usize);
        let bgra_slice =
            unsafe { std::slice::from_raw_parts_mut(bits as *mut u8, pixel_count * 4) };
        for i in 0..pixel_count {
            let src = i * 4;
            bgra_slice[src] = rgba[src + 2]; // B
            bgra_slice[src + 1] = rgba[src + 1]; // G
            bgra_slice[src + 2] = rgba[src]; // R
            bgra_slice[src + 3] = rgba[src + 3]; // A
        }

        let hbm_mask: HBITMAP = unsafe { CreateBitmap(width, height, 1, 1, None) };
        if hbm_mask.is_invalid() {
            unsafe {
                let _ = DeleteObject(hbm_color);
            }
            return Err(anyhow!("CreateBitmap mask failed"));
        }

        let icon_info = ICONINFO {
            fIcon: BOOL(1),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: hbm_mask,
            hbmColor: hbm_color,
        };
        let hicon = unsafe { CreateIconIndirect(&icon_info) };
        unsafe {
            let _ = DeleteObject(hbm_mask);
            let _ = DeleteObject(hbm_color);
        }
        hicon.context("CreateIconIndirect failed")
    }

    pub fn show_window(hwnd_raw: Option<isize>) {
        if let Some(raw) = hwnd_raw.filter(|&h| h != 0) {
            let hwnd = HWND(raw as *mut c_void);
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOW);
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
                let _ = SetForegroundWindow(hwnd);
            }
        }
    }

    pub fn hide_window(hwnd_raw: Option<isize>) {
        if let Some(raw) = hwnd_raw.filter(|&h| h != 0) {
            let hwnd = HWND(raw as *mut c_void);
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }

    pub fn is_window_visible(hwnd_raw: Option<isize>) -> bool {
        if let Some(raw) = hwnd_raw.filter(|&h| h != 0) {
            let hwnd = HWND(raw as *mut c_void);
            unsafe { IsWindowVisible(hwnd).as_bool() }
        } else {
            true
        }
    }

    fn get_monitor_work_and_rect(hwnd: HWND) -> Option<(RECT, RECT)> {
        let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        if hmon.0.is_null() {
            return None;
        }
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
            return None;
        }
        let mut rect = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
            return None;
        }
        Some((mi.rcWork, rect))
    }

    pub fn move_window_to_bottom_right(hwnd_raw: Option<isize>, margin_px: i32) {
        let Some(raw) = hwnd_raw.filter(|&h| h != 0) else {
            return;
        };
        let hwnd = HWND(raw as *mut c_void);
        let Some((work, rect)) = get_monitor_work_and_rect(hwnd) else {
            return;
        };
        let win_w = rect.right - rect.left;
        let win_h = rect.bottom - rect.top;
        let (x, y) = compute_bottom_right_pos(
            work.left,
            work.top,
            work.right,
            work.bottom,
            win_w,
            win_h,
            margin_px,
        );
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                None,
                x,
                y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    pub fn clamp_window_to_work_area(hwnd_raw: Option<isize>, margin_px: i32) {
        let Some(raw) = hwnd_raw.filter(|&h| h != 0) else {
            return;
        };
        let hwnd = HWND(raw as *mut c_void);
        let Some((work, rect)) = get_monitor_work_and_rect(hwnd) else {
            return;
        };
        let win_w = rect.right - rect.left;
        let win_h = rect.bottom - rect.top;
        let (x, y) = clamp_pos_to_work_area(
            rect.left,
            rect.top,
            work.left,
            work.top,
            work.right,
            work.bottom,
            win_w,
            win_h,
            margin_px,
        );
        if (x, y) != (rect.left, rect.top) {
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    x,
                    y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
    }

    fn compute_outer_size(
        hwnd: HWND,
        logical_w: f32,
        logical_h: f32,
        scale_factor: f32,
    ) -> (i32, i32) {
        let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
            scale_factor
        } else {
            1.0
        };
        let client_w = (logical_w * scale).round() as i32;
        let client_h = (logical_h * scale).round() as i32;

        let mut wr = RECT::default();
        let mut cr = RECT::default();
        let (frame_w, frame_h) = if unsafe { GetWindowRect(hwnd, &mut wr) }.is_ok()
            && unsafe { GetClientRect(hwnd, &mut cr) }.is_ok()
        {
            (
                ((wr.right - wr.left) - (cr.right - cr.left)).max(0),
                ((wr.bottom - wr.top) - (cr.bottom - cr.top)).max(0),
            )
        } else {
            (0, 0)
        };
        (client_w + frame_w, client_h + frame_h)
    }

    pub fn enter_miniplayer_window(
        hwnd_raw: Option<isize>,
        logical_w: f32,
        logical_h: f32,
        scale_factor: f32,
        margin_px: i32,
    ) {
        let Some(raw) = hwnd_raw.filter(|&h| h != 0) else {
            return;
        };
        let hwnd = HWND(raw as *mut c_void);
        unsafe {
            if IsZoomed(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
        }
        set_window_resize_style(hwnd, false, false);
        let (outer_w, outer_h) = compute_outer_size(hwnd, logical_w, logical_h, scale_factor);
        LOCKED_OUTER_WIDTH.store(outer_w, Ordering::Relaxed);
        MIN_OUTER_HEIGHT.store(outer_h, Ordering::Relaxed);
        MINIPLAYER_RESIZE_MODE.store(RESIZE_MINI_FIXED, Ordering::Relaxed);
        let (x, y) = if let Some((work, _)) = get_monitor_work_and_rect(hwnd) {
            compute_bottom_right_pos(
                work.left,
                work.top,
                work.right,
                work.bottom,
                outer_w,
                outer_h,
                margin_px,
            )
        } else {
            (margin_px, margin_px)
        };
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                x,
                y,
                outer_w,
                outer_h,
                SWP_SHOWWINDOW | SWP_FRAMECHANGED,
            );
            let _ = SetForegroundWindow(hwnd);
        }
    }

    pub fn exit_miniplayer_window(hwnd_raw: Option<isize>) {
        let Some(raw) = hwnd_raw.filter(|&h| h != 0) else {
            return;
        };
        let hwnd = HWND(raw as *mut c_void);
        MINIPLAYER_RESIZE_MODE.store(RESIZE_NORMAL, Ordering::Relaxed);
        LOCKED_OUTER_WIDTH.store(0, Ordering::Relaxed);
        MIN_OUTER_HEIGHT.store(0, Ordering::Relaxed);
        set_window_resize_style(hwnd, true, true);
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                HWND_NOTOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            let _ = ShowWindow(hwnd, SW_MAXIMIZE);
            let _ = SetForegroundWindow(hwnd);
        }
    }

    pub fn resize_miniplayer_window(
        hwnd_raw: Option<isize>,
        logical_w: f32,
        logical_h: f32,
        scale_factor: f32,
        margin_px: i32,
        allow_vertical_resize: bool,
    ) {
        let Some(raw) = hwnd_raw.filter(|&h| h != 0) else {
            return;
        };
        let hwnd = HWND(raw as *mut c_void);
        set_window_resize_style(hwnd, allow_vertical_resize, false);
        let (outer_w, outer_h) = compute_outer_size(hwnd, logical_w, logical_h, scale_factor);
        let (_, min_outer_h) = compute_outer_size(
            hwnd,
            logical_w,
            if allow_vertical_resize {
                300.0
            } else {
                logical_h
            },
            scale_factor,
        );
        LOCKED_OUTER_WIDTH.store(outer_w, Ordering::Relaxed);
        MIN_OUTER_HEIGHT.store(min_outer_h, Ordering::Relaxed);
        MINIPLAYER_RESIZE_MODE.store(
            if allow_vertical_resize {
                RESIZE_MINI_VERTICAL_ONLY
            } else {
                RESIZE_MINI_FIXED
            },
            Ordering::Relaxed,
        );
        let Some((work, rect)) = get_monitor_work_and_rect(hwnd) else {
            return;
        };
        let (x, y) = clamp_pos_to_work_area(
            rect.left,
            rect.top,
            work.left,
            work.top,
            work.right,
            work.bottom,
            outer_w,
            outer_h,
            margin_px,
        );
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                x,
                y,
                outer_w,
                outer_h,
                SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }

    pub struct SingleInstanceGuard(HANDLE);

    impl Drop for SingleInstanceGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    unsafe extern "system" fn enum_app_window_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let mut buf = [0u16; 256];
        let len = GetWindowTextW(hwnd, &mut buf);
        if len > 0 {
            let title = String::from_utf16_lossy(&buf[..len as usize]);
            if title.contains("Youtube Music Desktop") {
                let out = &mut *(lparam.0 as *mut Option<HWND>);
                *out = Some(hwnd);
                return BOOL(0);
            }
        }
        BOOL(1)
    }

    fn find_existing_app_window() -> Option<HWND> {
        let mut found: Option<HWND> = None;
        unsafe {
            let _ = EnumWindows(
                Some(enum_app_window_proc),
                LPARAM(&mut found as *mut Option<HWND> as isize),
            );
        }
        found.filter(|h| !h.0.is_null())
    }

    pub fn acquire_single_instance() -> anyhow::Result<Option<SingleInstanceGuard>> {
        let handle =
            unsafe { CreateMutexW(None, false, w!("Local\\ytmdesktop_single_instance_mutex")) }
                .context("CreateMutexW failed")?;

        let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        if already_exists {
            unsafe {
                if let Some(hwnd) = find_existing_app_window() {
                    let _ = ShowWindow(hwnd, SW_SHOW);
                    if IsIconic(hwnd).as_bool() {
                        let _ = ShowWindow(hwnd, SW_RESTORE);
                    }
                    let _ = SetForegroundWindow(hwnd);
                }
                let _ = CloseHandle(handle);
            }
            return Ok(None);
        }

        Ok(Some(SingleInstanceGuard(handle)))
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub struct TaskbarControls;

    impl TaskbarControls {
        pub fn new(
            _hwnd_raw: Option<isize>,
            _cmd_tx: mpsc::UnboundedSender<PlayerCommand>,
            _wake_ui: Arc<dyn Fn() + Send + Sync>,
        ) -> anyhow::Result<Self> {
            Ok(Self)
        }

        pub fn mark_needs_readd(&self) {}

        pub fn update(&mut self, _is_playing: bool) {}
    }

    pub fn show_window(_hwnd_raw: Option<isize>) {}

    pub fn hide_window(_hwnd_raw: Option<isize>) {}

    pub fn is_window_visible(_hwnd_raw: Option<isize>) -> bool {
        true
    }

    pub fn move_window_to_bottom_right(_hwnd_raw: Option<isize>, _margin_px: i32) {}

    pub fn clamp_window_to_work_area(_hwnd_raw: Option<isize>, _margin_px: i32) {}

    pub fn enter_miniplayer_window(
        _hwnd_raw: Option<isize>,
        _logical_w: f32,
        _logical_h: f32,
        _scale_factor: f32,
        _margin_px: i32,
    ) {
    }

    pub fn exit_miniplayer_window(_hwnd_raw: Option<isize>) {}

    pub fn resize_miniplayer_window(
        _hwnd_raw: Option<isize>,
        _logical_w: f32,
        _logical_h: f32,
        _scale_factor: f32,
        _margin_px: i32,
        _allow_vertical_resize: bool,
    ) {
    }

    pub struct SingleInstanceGuard;

    pub fn acquire_single_instance() -> anyhow::Result<Option<SingleInstanceGuard>> {
        Ok(Some(SingleInstanceGuard))
    }
}

pub use imp::{
    acquire_single_instance, clamp_window_to_work_area, enter_miniplayer_window,
    exit_miniplayer_window, hide_window, is_window_visible, move_window_to_bottom_right,
    resize_miniplayer_window, show_window, SingleInstanceGuard, TaskbarControls,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_all_four_taskbar_icons_with_expected_dimensions() {
        for kind in [
            IconKind::Previous,
            IconKind::Play,
            IconKind::Pause,
            IconKind::Next,
        ] {
            let rgba = render_icon_rgba(kind);
            assert_eq!(rgba.len(), ICON_SIZE * ICON_SIZE * 4);
            let opaque_pixels = rgba
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|px| px[3] == 255)
                .count();
            assert!(
                opaque_pixels > 20,
                "Expected visible opaque pixels for {kind:?}, got {opaque_pixels}"
            );
        }
    }

    #[test]
    fn computes_bottom_right_position_on_primary_monitor_with_taskbar() {
        // 1920x1080 monitor with 48px bottom taskbar => rcWork = (0, 0, 1920, 1032)
        let (x, y) = compute_bottom_right_pos(0, 0, 1920, 1032, 396, 254, 12);
        assert_eq!((x, y), (1920 - 396 - 12, 1032 - 254 - 12));
    }

    #[test]
    fn computes_bottom_right_position_on_secondary_monitor_with_negative_coords() {
        // Secondary monitor to the left: (-1920, 100, 0, 1140)
        let (x, y) = compute_bottom_right_pos(-1920, 100, 0, 1140, 396, 254, 12);
        assert_eq!((x, y), (-396 - 12, 1140 - 254 - 12));
    }

    #[test]
    fn clamps_oversized_window_to_work_area_top_left() {
        let (x, y) = compute_bottom_right_pos(100, 50, 400, 250, 500, 300, 12);
        assert_eq!((x, y), (100, 50));

        let (cx, cy) = clamp_pos_to_work_area(1600, 900, 0, 0, 1920, 1032, 396, 500, 12);
        assert_eq!((cx, cy), (1920 - 396 - 12, 1032 - 500 - 12));
    }

    #[test]
    fn maps_nchittest_edges_according_to_miniplayer_resize_mode() {
        // Normal mode preserves all hit-test values
        for hit in [10, 11, 12, 13, 14, 15, 16, 17] {
            assert_eq!(map_miniplayer_nchittest(RESIZE_NORMAL, hit), hit);
        }
        // Fixed mode blocks all resize edges/corners
        for hit in [10, 11, 12, 13, 14, 15, 16, 17] {
            assert_eq!(map_miniplayer_nchittest(RESIZE_MINI_FIXED, hit), 18);
        }
        // Vertical-only mode blocks horizontal edges and strips horizontal component from corners
        assert_eq!(map_miniplayer_nchittest(RESIZE_MINI_VERTICAL_ONLY, 10), 18); // HTLEFT -> HTBORDER
        assert_eq!(map_miniplayer_nchittest(RESIZE_MINI_VERTICAL_ONLY, 11), 18); // HTRIGHT -> HTBORDER
        assert_eq!(map_miniplayer_nchittest(RESIZE_MINI_VERTICAL_ONLY, 12), 12); // HTTOP -> HTTOP
        assert_eq!(map_miniplayer_nchittest(RESIZE_MINI_VERTICAL_ONLY, 13), 12); // HTTOPLEFT -> HTTOP
        assert_eq!(map_miniplayer_nchittest(RESIZE_MINI_VERTICAL_ONLY, 14), 12); // HTTOPRIGHT -> HTTOP
        assert_eq!(map_miniplayer_nchittest(RESIZE_MINI_VERTICAL_ONLY, 15), 15); // HTBOTTOM -> HTBOTTOM
        assert_eq!(map_miniplayer_nchittest(RESIZE_MINI_VERTICAL_ONLY, 16), 15); // HTBOTTOMLEFT -> HTBOTTOM
        assert_eq!(map_miniplayer_nchittest(RESIZE_MINI_VERTICAL_ONLY, 17), 15);
        // HTBOTTOMRIGHT -> HTBOTTOM
    }
}
