use egui::{
    epaint::{Mesh, Vertex},
    pos2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Painter, Rect, Stroke,
    Visuals,
};
use ytmd_core::ThemePreset;

// Legacy static constants aligned with Stream-Tube dark palette
#[allow(dead_code)]
pub const BG_PRIMARY: Color32 = Color32::from_rgb(15, 15, 15);
#[allow(dead_code)]
pub const BG_SURFACE: Color32 = Color32::from_rgb(24, 24, 24);
pub const BG_ELEVATED: Color32 = Color32::from_rgb(33, 33, 33);
#[allow(dead_code)]
pub const BG_PILL: Color32 = Color32::from_rgb(39, 39, 39);
pub const BORDER_SUBTLE: Color32 = Color32::from_rgb(48, 48, 48);
pub const ACCENT_RED: Color32 = Color32::from_rgb(255, 0, 51);
pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(241, 241, 241);
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(170, 170, 170);

pub const STREAM_ACCENT_SWATCHES: [(&str, [u8; 3]); 7] = [
    ("YouTube Red", [255, 0, 51]),
    ("Magenta", [233, 30, 99]),
    ("Purple", [156, 39, 176]),
    ("Blue", [33, 150, 243]),
    ("Teal", [0, 191, 165]),
    ("Green", [76, 175, 80]),
    ("Amber", [255, 152, 0]),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemePalette {
    pub bg_primary: Color32,
    pub bg_sidebar: Color32,
    pub bg_surface: Color32,
    pub bg_elevated: Color32,
    pub bg_dock: Color32,
    pub bg_pill: Color32,
    pub bg_pill_hover: Color32,
    pub bg_hover: Color32,
    pub border_subtle: Color32,
    pub accent: Color32,
    pub accent_soft: Color32,
    pub link: Color32,
    pub chip_active_bg: Color32,
    pub chip_active_fg: Color32,
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub text_tertiary: Color32,
    pub is_light: bool,
}

impl ThemePalette {
    pub fn from_preset(
        preset: ThemePreset,
        dynamic_accent: Option<Color32>,
        custom_accent: Option<[u8; 3]>,
    ) -> Self {
        let mut p = match preset {
            // Stream-Tube signature crisp dark theme (#0F0F0F / #212121 / #FF0033)
            ThemePreset::EditorialNoir => Self {
                bg_primary: Color32::from_rgb(13, 14, 18),
                bg_sidebar: Color32::from_rgb(17, 18, 23),
                bg_surface: Color32::from_rgb(24, 25, 32),
                bg_elevated: Color32::from_rgb(34, 35, 43),
                bg_dock: Color32::from_rgb(20, 21, 27),
                bg_pill: Color32::from_rgb(32, 33, 41),
                bg_pill_hover: Color32::from_rgb(58, 58, 58),
                bg_hover: Color32::from_rgb(37, 38, 47),
                border_subtle: Color32::from_rgb(48, 50, 60),
                accent: Color32::from_rgb(255, 67, 99),
                accent_soft: Color32::from_rgba_unmultiplied(255, 0, 51, 32),
                link: Color32::from_rgb(62, 166, 255),
                chip_active_bg: Color32::from_rgb(241, 241, 241),
                chip_active_fg: Color32::from_rgb(15, 15, 15),
                text_primary: Color32::from_rgb(241, 241, 241),
                text_secondary: Color32::from_rgb(178, 180, 192),
                text_tertiary: Color32::from_rgb(140, 143, 161),
                is_light: false,
            },
            ThemePreset::CrimsonStudio => Self {
                bg_primary: Color32::from_rgb(10, 10, 11),
                bg_sidebar: Color32::from_rgb(10, 10, 11),
                bg_surface: Color32::from_rgb(20, 20, 22),
                bg_elevated: Color32::from_rgb(30, 30, 33),
                bg_dock: Color32::from_rgb(17, 17, 19),
                bg_pill: Color32::from_rgb(34, 34, 38),
                bg_pill_hover: Color32::from_rgb(50, 50, 56),
                bg_hover: Color32::from_rgb(42, 42, 47),
                border_subtle: Color32::from_rgb(46, 46, 52),
                accent: Color32::from_rgb(238, 56, 56),
                accent_soft: Color32::from_rgba_unmultiplied(238, 56, 56, 36),
                link: Color32::from_rgb(62, 166, 255),
                chip_active_bg: Color32::from_rgb(252, 252, 252),
                chip_active_fg: Color32::from_rgb(10, 10, 11),
                text_primary: Color32::from_rgb(252, 252, 252),
                text_secondary: Color32::from_rgb(168, 168, 174),
                text_tertiary: Color32::from_rgb(116, 116, 124),
                is_light: false,
            },
            ThemePreset::NordicSlate => Self {
                bg_primary: Color32::from_rgb(17, 21, 28),
                bg_sidebar: Color32::from_rgb(17, 21, 28),
                bg_surface: Color32::from_rgb(25, 31, 41),
                bg_elevated: Color32::from_rgb(34, 42, 56),
                bg_dock: Color32::from_rgb(21, 26, 35),
                bg_pill: Color32::from_rgb(38, 47, 62),
                bg_pill_hover: Color32::from_rgb(52, 64, 84),
                bg_hover: Color32::from_rgb(44, 54, 70),
                border_subtle: Color32::from_rgb(56, 68, 88),
                accent: Color32::from_rgb(112, 184, 232),
                accent_soft: Color32::from_rgba_unmultiplied(112, 184, 232, 36),
                link: Color32::from_rgb(112, 184, 232),
                chip_active_bg: Color32::from_rgb(236, 241, 248),
                chip_active_fg: Color32::from_rgb(17, 21, 28),
                text_primary: Color32::from_rgb(236, 241, 248),
                text_secondary: Color32::from_rgb(154, 168, 188),
                text_tertiary: Color32::from_rgb(108, 122, 144),
                is_light: false,
            },
            ThemePreset::WarmPaper => Self {
                bg_primary: Color32::from_rgb(255, 255, 255),
                bg_sidebar: Color32::from_rgb(255, 255, 255),
                bg_surface: Color32::from_rgb(245, 245, 245),
                bg_elevated: Color32::from_rgb(238, 238, 238),
                bg_dock: Color32::from_rgb(249, 249, 249),
                bg_pill: Color32::from_rgb(242, 242, 242),
                bg_pill_hover: Color32::from_rgb(229, 229, 229),
                bg_hover: Color32::from_rgb(235, 235, 235),
                border_subtle: Color32::from_rgb(224, 224, 224),
                accent: Color32::from_rgb(255, 0, 51),
                accent_soft: Color32::from_rgba_unmultiplied(255, 0, 51, 24),
                link: Color32::from_rgb(6, 95, 212),
                chip_active_bg: Color32::from_rgb(15, 15, 15),
                chip_active_fg: Color32::from_rgb(255, 255, 255),
                text_primary: Color32::from_rgb(15, 15, 15),
                text_secondary: Color32::from_rgb(96, 96, 96),
                text_tertiary: Color32::from_rgb(144, 144, 144),
                is_light: true,
            },
            ThemePreset::AmoledPitch => Self {
                bg_primary: Color32::from_rgb(0, 0, 0),
                bg_sidebar: Color32::from_rgb(0, 0, 0),
                bg_surface: Color32::from_rgb(14, 14, 16),
                bg_elevated: Color32::from_rgb(22, 22, 25),
                bg_dock: Color32::from_rgb(10, 10, 12),
                bg_pill: Color32::from_rgb(24, 24, 28),
                bg_pill_hover: Color32::from_rgb(40, 40, 46),
                bg_hover: Color32::from_rgb(30, 30, 34),
                border_subtle: Color32::from_rgb(38, 38, 44),
                accent: Color32::from_rgb(255, 0, 51),
                accent_soft: Color32::from_rgba_unmultiplied(255, 0, 51, 34),
                link: Color32::from_rgb(62, 166, 255),
                chip_active_bg: Color32::from_rgb(250, 250, 252),
                chip_active_fg: Color32::from_rgb(0, 0, 0),
                text_primary: Color32::from_rgb(250, 250, 252),
                text_secondary: Color32::from_rgb(148, 150, 160),
                text_tertiary: Color32::from_rgb(102, 104, 114),
                is_light: false,
            },
            ThemePreset::SynthDusk => Self {
                bg_primary: Color32::from_rgb(14, 11, 24),
                bg_sidebar: Color32::from_rgb(14, 11, 24),
                bg_surface: Color32::from_rgb(24, 19, 40),
                bg_elevated: Color32::from_rgb(34, 27, 56),
                bg_dock: Color32::from_rgb(20, 16, 34),
                bg_pill: Color32::from_rgb(38, 30, 62),
                bg_pill_hover: Color32::from_rgb(54, 43, 86),
                bg_hover: Color32::from_rgb(44, 35, 72),
                border_subtle: Color32::from_rgb(62, 50, 96),
                accent: Color32::from_rgb(218, 112, 214),
                accent_soft: Color32::from_rgba_unmultiplied(218, 112, 214, 38),
                link: Color32::from_rgb(138, 180, 248),
                chip_active_bg: Color32::from_rgb(246, 242, 255),
                chip_active_fg: Color32::from_rgb(14, 11, 24),
                text_primary: Color32::from_rgb(246, 242, 255),
                text_secondary: Color32::from_rgb(172, 160, 198),
                text_tertiary: Color32::from_rgb(120, 110, 146),
                is_light: false,
            },
        };

        if let Some([r, g, b]) = custom_accent {
            p.accent = Color32::from_rgb(r, g, b);
            p.accent_soft =
                Color32::from_rgba_unmultiplied(r, g, b, if p.is_light { 26 } else { 36 });
        } else if let Some(dyn_c) = dynamic_accent {
            p.accent = dyn_c;
            p.accent_soft = Color32::from_rgba_unmultiplied(
                dyn_c.r(),
                dyn_c.g(),
                dyn_c.b(),
                if p.is_light { 26 } else { 36 },
            );
        }
        p
    }
}

pub(super) fn mix_color(base: Color32, tint: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let r = (base.r() as f32 * (1.0 - t) + tint.r() as f32 * t) as u8;
    let g = (base.g() as f32 * (1.0 - t) + tint.g() as f32 * t) as u8;
    let b = (base.b() as f32 * (1.0 - t) + tint.b() as f32 * t) as u8;
    Color32::from_rgb(r, g, b)
}

pub fn paint_editorial_backdrop(
    painter: &Painter,
    rect: Rect,
    palette: &ThemePalette,
    time_secs: f64,
    animate: bool,
) {
    painter.rect_filled(rect, 0.0, palette.bg_primary);
    // Stream-Tube style keeps the main canvas crisp & flat unless ambient backdrop is enabled
    if !animate {
        return;
    }
    let top_h = (rect.height() * 0.42).min(320.0);
    if top_h <= 1.0 {
        return;
    }

    let drift = (time_secs * 0.35).sin() as f32 * 0.14;
    let strength = if palette.is_light { 0.08 } else { 0.13 };

    let c_left = mix_color(palette.bg_primary, palette.accent, strength * (0.9 + drift));
    let c_mid = mix_color(palette.bg_primary, palette.accent, strength * 0.55);
    let c_right = mix_color(
        palette.bg_primary,
        Color32::from_rgb(
            palette.accent.b(),
            palette.accent.r().saturating_add(20),
            palette.accent.g().saturating_add(30),
        ),
        strength * (0.7 - drift * 0.6),
    );

    let mut mesh = Mesh::default();
    let x0 = rect.left();
    let x_mid = rect.left() + rect.width() * (0.5 + drift * 0.5);
    let x1 = rect.right();
    let y0 = rect.top();
    let y1 = rect.top() + top_h;

    mesh.vertices.push(Vertex {
        pos: pos2(x0, y0),
        uv: pos2(0.0, 0.0),
        color: c_left,
    });
    mesh.vertices.push(Vertex {
        pos: pos2(x_mid, y0),
        uv: pos2(0.0, 0.0),
        color: c_mid,
    });
    mesh.vertices.push(Vertex {
        pos: pos2(x1, y0),
        uv: pos2(0.0, 0.0),
        color: c_right,
    });
    mesh.vertices.push(Vertex {
        pos: pos2(x0, y1),
        uv: pos2(0.0, 0.0),
        color: palette.bg_primary,
    });
    mesh.vertices.push(Vertex {
        pos: pos2(x_mid, y1),
        uv: pos2(0.0, 0.0),
        color: palette.bg_primary,
    });
    mesh.vertices.push(Vertex {
        pos: pos2(x1, y1),
        uv: pos2(0.0, 0.0),
        color: palette.bg_primary,
    });

    mesh.indices
        .extend_from_slice(&[0, 1, 3, 1, 4, 3, 1, 2, 4, 2, 5, 4]);
    painter.add(egui::Shape::mesh(mesh));
}

pub fn apply_fonts(ctx: &egui::Context, alternate: bool) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "WorkSans".to_owned(),
        FontData::from_static(include_bytes!(
            "../../../../assets/fonts/WorkSans-VariableFont_wght.ttf"
        ))
        .into(),
    );
    fonts.font_data.insert(
        "OpenSans".to_owned(),
        FontData::from_static(include_bytes!(
            "../../../../assets/fonts/OpenSans-VariableFont_wdth,wght.ttf"
        ))
        .into(),
    );
    if let Some(fam) = fonts.families.get_mut(&FontFamily::Proportional) {
        fam.insert(0, "OpenSans".to_owned());
        fam.insert(if alternate { 1 } else { 0 }, "WorkSans".to_owned());
    }
    ctx.set_fonts(fonts);
}

pub fn apply_palette(ctx: &egui::Context, p: &ThemePalette) {
    let mut visuals = if p.is_light {
        Visuals::light()
    } else {
        Visuals::dark()
    };
    visuals.window_fill = p.bg_primary;
    visuals.panel_fill = p.bg_primary;
    visuals.faint_bg_color = p.bg_surface;
    visuals.extreme_bg_color = p.bg_primary;
    visuals.widgets.noninteractive.bg_fill = p.bg_surface;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    visuals.widgets.inactive.bg_fill = p.bg_elevated;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    visuals.widgets.hovered.bg_fill = p.bg_hover;
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    visuals.widgets.active.bg_fill = p.accent;
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.selection.bg_fill = p.accent;
    visuals.selection.stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.window_corner_radius = CornerRadius::same(12);
    ctx.set_visuals(visuals);
}

pub fn apply_ytm_theme(ctx: &egui::Context) {
    apply_fonts(ctx, false);
    let p = ThemePalette::from_preset(ThemePreset::EditorialNoir, None, None);
    apply_palette(ctx, &p);
}

pub fn format_duration(secs: u64) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Display {
    pub still: bool,
    pub hide_featured: bool,
    pub home_favorites: bool,
    pub english: bool,
}
pub(super) fn set_display(ctx: &egui::Context, cfg: &ytmd_core::AppConfig) {
    let display = Display {
        still: cfg.reduce_motion,
        hide_featured: cfg.hide_featured,
        home_favorites: cfg.home_favorites,
        english: cfg.appearance.language == ytmd_core::AppLanguage::En,
    };
    ctx.data_mut(|d| d.insert_temp(egui::Id::new("display_options"), display));
}
pub(super) fn display(ctx: &egui::Context) -> Display {
    ctx.data(|d| {
        d.get_temp(egui::Id::new("display_options"))
            .unwrap_or_default()
    })
}
pub(super) fn hover(ui: &egui::Ui, r: &egui::Response) -> f32 {
    if display(ui.ctx()).still {
        return if r.hovered() { 1. } else { 0. };
    }
    ui.ctx()
        .animate_bool_with_time(r.id.with("hover"), r.hovered(), 0.16)
}
pub(super) fn ink(bg: Color32) -> Color32 {
    if (bg.r() as f32 * 0.299 + bg.g() as f32 * 0.587 + bg.b() as f32 * 0.114) > 148. {
        Color32::from_rgb(14, 14, 19)
    } else {
        Color32::WHITE
    }
}
