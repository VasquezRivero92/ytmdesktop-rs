use std::time::Instant;
use ytmd_core::PlayerState;

#[derive(Default)]
pub(super) struct Metrics {
    pub open: bool,
    pub hidden: bool,
    start: Option<Instant>,
    frames: u32,
    rate: f32,
    memory: Option<(f64, f64)>,
    cpu: Option<(Instant, f64)>,
    load: Option<f64>,
}
impl Metrics {
    pub fn frame(&mut self, ctx: &egui::Context) {
        if ctx.input_mut(|i| {
            i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Key::P)
        }) {
            self.open = !self.open;
        }
        if !self.open {
            self.start = None;
            self.frames = 0;
            self.cpu = None;
            self.load = None;
            return;
        }
        let now = Instant::now();
        let elapsed = now
            .duration_since(*self.start.get_or_insert(now))
            .as_secs_f32();
        self.frames += 1;
        if elapsed >= 1. {
            self.rate = self.frames as f32 / elapsed;
            self.start = Some(now);
            self.frames = 0;
            if let Some((working, peak, total)) = sample() {
                self.memory = Some((working, peak));
                if let Some((then, prev)) = self.cpu.replace((now, total)) {
                    let cores = std::thread::available_parallelism().map_or(1, usize::from);
                    self.load = Some(
                        ((total - prev) * 100.
                            / now.duration_since(then).as_secs_f64()
                            / cores as f64)
                            .clamp(0., 100.),
                    );
                }
            }
        }
    }
    pub fn draw(
        &mut self,
        ctx: &egui::Context,
        (bytes, textures, loading): (usize, usize, usize),
        state: &PlayerState,
    ) {
        egui::Window::new("Rendimiento")
            .open(&mut self.open)
            .resizable(false)
            .show(ctx, |ui| {
                ui.strong("Proceso");
                if let Some((working, peak)) = self.memory {
                    ui.label(format!(
                        "RAM residente   {working:.1} MiB   ·   Máximo   {peak:.1} MiB"
                    ));
                }
                if let Some(load) = self.load {
                    ui.label(format!("CPU   {load:.2} %"));
                }
                ui.label(format!(
                    "Actualizaciones de interfaz   {:.1} / s",
                    self.rate
                ));
                ui.small("La frecuencia baja cuando la pantalla está en reposo.");
                ui.separator();
                ui.strong("Portadas");
                let mib = bytes as f32 / 1048576.;
                ui.add(egui::ProgressBar::new(mib / 24.).text(format!("{mib:.1} / 24 MiB")));
                ui.label(format!("{textures} texturas   ·   {loading} pendientes"));
                ui.separator();
                let len = state.queue.as_ref().map_or(0, |q| q.items.len());
                ui.label(format!("Cola   {len} canciones"));
                if let Some(quality) = &state.audio_quality {
                    ui.label(quality);
                }
            });
    }
}

#[cfg(not(windows))]
fn sample() -> Option<(f64, f64, f64)> {
    None
}
#[cfg(windows)]
fn sample() -> Option<(f64, f64, f64)> {
    // PROCESS_MEMORY_COUNTERS and FILETIME use native pointer-sized fields and 100 ns ticks.
    #[repr(C)]
    #[derive(Default)]
    struct Counters {
        size: u32,
        faults: u32,
        peak: usize,
        current: usize,
        quota: [usize; 6],
    }
    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct Time {
        low: u32,
        high: u32,
    }
    impl Time {
        fn seconds(self) -> f64 {
            ((self.high as u64) << 32 | self.low as u64) as f64 / 10_000_000.
        }
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn GetProcessTimes(
            process: isize,
            created: *mut Time,
            exit: *mut Time,
            kernel: *mut Time,
            user: *mut Time,
        ) -> i32;
        fn K32GetProcessMemoryInfo(process: isize, stats: *mut Counters, size: u32) -> i32;
    }
    let mut m = Counters {
        size: std::mem::size_of::<Counters>() as u32,
        ..Default::default()
    };
    let [mut created, mut exit, mut kernel, mut user] = [Time::default(); 4];
    // The pseudo-handle is for this process only. All output pointers live through the calls.
    unsafe {
        let process = GetCurrentProcess();
        if GetProcessTimes(process, &mut created, &mut exit, &mut kernel, &mut user) == 0
            || K32GetProcessMemoryInfo(process, &mut m, m.size) == 0
        {
            return None;
        }
    }
    Some((
        m.current as f64 / 1048576.,
        m.peak as f64 / 1048576.,
        kernel.seconds() + user.seconds(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[test]
    fn process_metrics_available() {
        let (working, peak, cpu) = sample().unwrap();
        assert!(working > 0. && peak >= working && cpu >= 0.);
    }
    #[tokio::test]
    async fn queue_ui_offline() {
        use super::super::{theme, views};
        use std::hint::black_box;
        let store = ytmd_core::PlayerStateStore::new(80, false);
        let items = (0..1000)
            .map(|i| ytmd_core::PlayerQueueItem {
                video_id: i.to_string(),
                title: format!("Pista de prueba {i}"),
                author: "Artista".into(),
                duration: "3:00".into(),
                duration_seconds: 180,
                selected: false,
                album: None,
                album_id: None,
                channel_id: None,
                counterparts: None,
                thumbnails: vec![],
            })
            .collect();
        let state = store.set_queue_items(items, 10).await;
        let q = state.queue.as_ref().unwrap();
        let start = Instant::now();
        for _ in 0..500 {
            black_box(q.as_ref().clone());
        }
        let copy = start.elapsed().as_secs_f64() * 1e6 / 500.;
        let start = Instant::now();
        for _ in 0..500 {
            black_box(state.clone());
        }
        let shared = start.elapsed().as_secs_f64() * 1e6 / 500.;
        let ctx = egui::Context::default();
        let palette =
            theme::ThemePalette::from_preset(ytmd_core::ThemePreset::EditorialNoir, None, None);
        let mut images =
            crate::image_cache::ImageCache::new(tokio::runtime::Handle::current(), None);
        let (tx, _rx) = ytmd_core::player_command_channel(16, 8);
        let mut times = Vec::new();
        for i in 0..105 {
            let start = Instant::now();
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1180., 760.),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        views::render_queue(ui, &state, &palette, &mut images, &tx)
                    });
                },
            );
            assert!(!output.shapes.is_empty() && output.shapes.len() < 1000);
            black_box(ctx.tessellate(output.shapes, output.pixels_per_point));
            if i >= 5 {
                times.push(start.elapsed().as_micros());
            }
        }
        times.sort_unstable();
        println!("1000 tracks | full queue copy {copy:.3} us | shared state {shared:.3} us | egui CPU median {} us, p95 {} us",times[49],times[94]);
        assert_eq!(images.usage(), (0, 0, 0));
    }

    #[tokio::test]
    async fn playlist_10k_entries_and_100_minimize_restore_cycles_stay_responsive() {
        use crate::ui::{theme, views};
        use std::hint::black_box;
        let store = ytmd_core::PlayerStateStore::new(80, false);
        let items = (0..10_000)
            .map(|i| ytmd_core::PlayerQueueItem {
                video_id: format!("vid_{i}"),
                title: format!("Pista 10k {i}"),
                author: "Artista".into(),
                duration: "3:30".into(),
                duration_seconds: 210,
                selected: false,
                album: None,
                album_id: None,
                channel_id: None,
                counterparts: None,
                thumbnails: vec![],
            })
            .collect();
        let state = store.set_queue_items(items, 500).await;
        let ctx = egui::Context::default();
        let palette =
            theme::ThemePalette::from_preset(ytmd_core::ThemePreset::EditorialNoir, None, None);
        let mut images =
            crate::image_cache::ImageCache::new(tokio::runtime::Handle::current(), None);
        let (tx, _rx) = ytmd_core::player_command_channel(16, 8);

        for cycle in 0..100 {
            // Alternate minimized (small rect) and restored (1180x760) viewport sizes.
            let size = if cycle % 2 == 0 {
                egui::vec2(1180., 760.)
            } else {
                egui::vec2(320., 180.)
            };
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        views::render_queue(ui, &state, &palette, &mut images, &tx)
                    });
                },
            );
            assert!(!output.shapes.is_empty());
            black_box(ctx.tessellate(output.shapes, output.pixels_per_point));
        }
        assert_eq!(images.usage(), (0, 0, 0));
    }
}
