use super::*;
use egui::{epaint::Primitive, ColorImage, TextureId};
use std::collections::HashMap;
use ytmd_core::{ShelfItem, VideoDetails};

// Offline regression fixture. Only the test binary includes the software renderer.
fn fixture(ctx: &egui::Context) -> YtmdApp {
    let cfg = AppConfig::default();
    let mut app = YtmdApp::new(
        ctx,
        tokio::runtime::Handle::current(),
        ytmd_core::player_command_channel(16, 8).0,
        Arc::new(RwLock::new(cfg.clone())),
        cfg,
        broadcast::channel(16).1,
        mpsc::channel(8).1,
        AudioEngine::silent_for_ui_tests(),
        None,
    );
    let titles = [
        ("Bajo la misma luz", "Marea Norte"),
        ("Luna de papel", "Las Brisas"),
        ("El camino azul", "Milo Vega"),
        ("Vértigo", "Horizonte Sur"),
        ("Puerto de cristal", "Clara Sol"),
        ("A media voz", "Jardín de Sal"),
        (
            "Amanecer en los tejados de la ciudad",
            "Vera y los Planetas",
        ),
    ];
    let items: Vec<_> = titles
        .iter()
        .enumerate()
        .map(|(i, (title, artist))| ShelfItem {
            title: title.to_string(),
            subtitle: artist.to_string(),
            thumbnails: vec![],
            video_id: Some(i.to_string()),
            playlist_id: None,
            browse_id: None,
        })
        .collect();
    app.views.home_shelves = vec![
        ShelfSection {
            title: "Selección para hoy".into(),
            items: items.clone(),
        },
        ShelfSection {
            title: "Para desconectar".into(),
            items: items.iter().rev().cloned().collect(),
        },
    ];
    let mut queue = ytmd_core::PlayerQueue {
        items: super::discover::section_queue(&app.views.home_shelves[0]),
        selected_item_index: 2,
        ..Default::default()
    };
    for (i, item) in queue.items.iter_mut().enumerate() {
        item.selected = i == 2;
        item.duration = "3:12".into();
        item.duration_seconds = 192;
    }
    app.player_state.queue = Some(Arc::new(queue));
    app.views.home_loaded = true;
    app.local_history = items
        .iter()
        .rev()
        .take(4)
        .map(|i| ytmd_core::PlayerQueueItem {
            title: i.title.clone(),
            author: i.subtitle.clone(),
            duration: "3:12".into(),
            duration_seconds: 192,
            selected: false,
            video_id: i.video_id.clone().unwrap(),
            album: None,
            album_id: None,
            channel_id: None,
            counterparts: None,
            thumbnails: vec![],
        })
        .collect();
    app.player_state.video_details = Some(VideoDetails {
        title: items[2].title.clone(),
        author: items[2].subtitle.clone(),
        album: Some("Líneas de agua".into()),
        album_id: None,
        channel_id: String::new(),
        duration_seconds: 192,
        id: "2".into(),
        thumbnails: vec![],
        like_status: Default::default(),
        video_type: Default::default(),
        is_live: false,
    });
    app.player_state.video_progress = 72.;
    app.player_state.track_state = ytmd_core::VideoState::Paused;
    app
}

#[tokio::test]
async fn section_preserves_playable_order() {
    let app = fixture(&egui::Context::default());
    let mut section = app.views.home_shelves[0].clone();
    section.items[0].video_id = None;
    let tracks = super::discover::section_queue(&section);
    assert_eq!(
        tracks
            .iter()
            .map(|item| item.video_id.as_str())
            .collect::<Vec<_>>(),
        ["1", "2", "3", "4", "5", "6"]
    );
}

#[tokio::test]
async fn offline_layouts() {
    let capture = std::env::var_os("YTMD_UI_PREVIEW").is_some();
    for (width, height, name) in [
        (1180, 760, "inicio"),
        (820, 650, "compacta"),
        (440, 610, "estrecha"),
        (340, 510, "minima"),
        (1920, 1000, "maximizada"),
        (1250, 780, "reproductor"),
        (1100, 720, "claro"),
        (590, 680, "cancion"),
        (1280, 800, "inmersiva"),
        (1150, 785, "temas"),
        (480, 650, "ajustes"),
        (1180, 810, "resumen"),
        (465, 680, "semana"),
        (970, 680, "historial"),
        (1070, 790, "mezcla"),
        (1100, 730, "actualizaciones"),
    ] {
        let ctx = egui::Context::default();
        let mut app = fixture(&ctx);
        if name == "reproductor" || name == "cancion" {
            app.nav = NavPage::NowPlaying;
        }
        if name == "inmersiva" {
            app.extras.immersive = true;
        }
        if name == "temas" || name == "ajustes" {
            app.nav = NavPage::Settings;
            app.settings_ui.tab = SettingsTab::Appearance;
        }
        if matches!(name, "resumen" | "semana" | "historial") {
            app.nav = NavPage::History;
            if name != "historial" {
                let d = &mut app.extras.dashboard;
                d.visible = true;
                d.days = 7;
                let mut s = crate::history::Summary {
                    days: 7,
                    minutes: 324,
                    prior_minutes: 260,
                    plays: 97,
                    unique_songs: 42,
                    active_days: 6,
                    ..Default::default()
                };
                s.daily = [30., 63., 0., 42., 85., 66., 38.]
                    .into_iter()
                    .enumerate()
                    .map(|(i, v)| (format!("2026-12-{}", 25 + i), v))
                    .collect();
                for (i, t) in app.views.home_shelves[0].items.iter().enumerate() {
                    let count = 13 - i as u64;
                    s.artists.push((t.subtitle.clone(), count));
                    s.songs.push(crate::history::Track {
                        id: i.to_string(),
                        title: t.title.clone(),
                        artist: t.subtitle.clone(),
                        count,
                    });
                }
                d.data = Some(s);
            }
        }
        if name == "mezcla" {
            app.extras.options = true;
            app.local_config.smart_mix = true;
        }
        if name == "actualizaciones" {
            app.nav = NavPage::Settings;
            app.settings_ui.tab = SettingsTab::About;
        }
        if name == "claro" {
            app.local_config.appearance.theme_preset = ytmd_core::ThemePreset::WarmPaper;
        }
        app.local_config.reduce_motion = true;
        let mut textures = HashMap::new();
        for frame in 0..4 {
            let screen = egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width as f32, height as f32),
            );
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(frame as f64),
                    ..Default::default()
                },
                |ctx| app.render(ctx),
            );
            for (id, delta) in output.textures_delta.set {
                let img = match delta.image {
                    egui::ImageData::Color(img) => (*img).clone(),
                    egui::ImageData::Font(f) => ColorImage {
                        size: f.size,
                        pixels: f.srgba_pixels(None).collect(),
                    },
                };
                if let Some([x, y]) = delta.pos {
                    let target: &mut ColorImage = textures.get_mut(&id).unwrap();
                    for j in 0..img.height() {
                        for i in 0..img.width() {
                            target[(x + i, y + j)] = img[(i, j)];
                        }
                    }
                } else {
                    textures.insert(id, img);
                }
            }
            let shapes = ctx.tessellate(output.shapes, output.pixels_per_point);
            assert!(!shapes.is_empty());
            for shape in &shapes {
                if let Primitive::Mesh(m) = &shape.primitive {
                    assert!(m.vertices.iter().all(|v| v.pos.is_finite()));
                }
            }
            if frame == 3 && capture {
                raster(&textures, shapes, width, height, name);
            }
        }
    }
}

fn raster(
    textures: &HashMap<TextureId, ColorImage>,
    shapes: Vec<egui::ClippedPrimitive>,
    width: u32,
    height: u32,
    name: &str,
) {
    let mut dst = image::RgbImage::new(width, height);
    for shape in shapes {
        let Primitive::Mesh(mesh) = shape.primitive else {
            continue;
        };
        let tex = &textures[&mesh.texture_id];
        for tri in mesh.indices.as_chunks::<3>().0 {
            let [a, b, c] = [0, 1, 2].map(|k| mesh.vertices[tri[k] as usize]);
            let mut bounds = egui::Rect::from_two_pos(a.pos, b.pos);
            bounds.extend_with(c.pos);
            let bounds = bounds.intersect(shape.clip_rect);
            let cross = |a: Vec2, b: Vec2| a.x * b.y - a.y * b.x;
            let u = b.pos - a.pos;
            let v = c.pos - a.pos;
            let det = cross(u, v);
            if det.abs() < 1e-7 {
                continue;
            }
            for y in bounds.top() as u32..(bounds.bottom().ceil() as u32).min(height) {
                for x in bounds.left() as u32..(bounds.right().ceil() as u32).min(width) {
                    let point = egui::pos2(x as f32 + 0.5, y as f32 + 0.5) - a.pos;
                    let j = cross(point, v) / det;
                    let k = cross(u, point) / det;
                    let i = 1. - j - k;
                    if i < -1e-5 || j < -1e-5 || k < -1e-5 {
                        continue;
                    }
                    let uv = a.uv.to_vec2() * i + b.uv.to_vec2() * j + c.uv.to_vec2() * k;
                    let pix = tex[(
                        ((uv.x * tex.width() as f32) as usize).min(tex.width() - 1),
                        ((uv.y * tex.height() as f32) as usize).min(tex.height() - 1),
                    )];
                    let channel = |idx: usize| {
                        (a.color[idx] as f32 * i
                            + b.color[idx] as f32 * j
                            + c.color[idx] as f32 * k)
                            * pix[idx] as f32
                            / 255.
                    };
                    let dst = dst.get_pixel_mut(x, y);
                    for ch in 0..3 {
                        dst[ch] = (channel(ch) + dst[ch] as f32 * (1. - channel(3) / 255.)) as u8;
                    }
                }
            }
        }
    }
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist/preview-4.0.1");
    std::fs::create_dir_all(&dir).unwrap();
    dst.save(dir.join(format!("{name}.png"))).unwrap();
}
