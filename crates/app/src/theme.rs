use egui::{Color32, CornerRadius, FontId, Margin, Stroke, TextStyle, Vec2};
use eightmb_core::constants::CodecGroup;

pub const BG_BASE: Color32 = Color32::from_rgb(14, 16, 20);
pub const BG_RAIL: Color32 = Color32::from_rgb(18, 21, 27);
pub const BG_PANEL: Color32 = Color32::from_rgb(22, 26, 34);
pub const BG_SURFACE: Color32 = Color32::from_rgb(28, 33, 44);
pub const BG_ELEVATED: Color32 = Color32::from_rgb(35, 41, 55);

pub const BORDER_HAIRLINE: Color32 = Color32::from_rgb(38, 44, 58);
pub const BORDER_STRONG: Color32 = Color32::from_rgb(56, 66, 86);

pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(243, 244, 246);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(156, 163, 175);
pub const TEXT_DIM: Color32 = Color32::from_rgb(107, 114, 128);

pub const ACCENT_BLUE: Color32 = Color32::from_rgb(59, 130, 246);
pub const ACCENT_BLUE_HOVER: Color32 = Color32::from_rgb(96, 165, 250);
pub const ACCENT_CYAN: Color32 = Color32::from_rgb(56, 189, 248);
pub const ACCENT_BG: Color32 = Color32::from_rgb(22, 36, 64);

pub const GREEN: Color32 = Color32::from_rgb(34, 197, 94);
pub const GREEN_BG: Color32 = Color32::from_rgb(14, 42, 26);
pub const AMBER: Color32 = Color32::from_rgb(245, 158, 11);
pub const AMBER_BG: Color32 = Color32::from_rgb(46, 32, 12);
pub const RED: Color32 = Color32::from_rgb(239, 68, 68);
pub const RED_BG: Color32 = Color32::from_rgb(48, 18, 22);
pub const PURPLE: Color32 = Color32::from_rgb(192, 132, 252);

pub fn apply_workstation_theme(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    let mut style = (*ctx.style_of(egui::Theme::Dark)).clone();
    let mut visuals = egui::Visuals::dark();

    visuals.window_fill = BG_PANEL;
    visuals.panel_fill = BG_BASE;
    visuals.faint_bg_color = BG_SURFACE;
    visuals.extreme_bg_color = Color32::from_rgb(10, 12, 16);
    visuals.window_stroke = Stroke::new(1.0, BORDER_HAIRLINE);
    visuals.window_corner_radius = CornerRadius::same(8);
    visuals.menu_corner_radius = CornerRadius::same(6);
    visuals.selection.bg_fill = ACCENT_BG;
    visuals.selection.stroke = Stroke::new(1.0, ACCENT_BLUE);
    visuals.hyperlink_color = ACCENT_CYAN;

    visuals.widgets.noninteractive.bg_fill = BG_SURFACE;
    visuals.widgets.noninteractive.weak_bg_fill = BG_PANEL;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER_HAIRLINE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(5);

    visuals.widgets.inactive.bg_fill = BG_SURFACE;
    visuals.widgets.inactive.weak_bg_fill = BG_SURFACE;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER_HAIRLINE);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(5);

    visuals.widgets.hovered.bg_fill = BG_ELEVATED;
    visuals.widgets.hovered.weak_bg_fill = BG_ELEVATED;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, BORDER_STRONG);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, Color32::WHITE);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(5);

    visuals.widgets.active.bg_fill = ACCENT_BG;
    visuals.widgets.active.weak_bg_fill = ACCENT_BG;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT_BLUE);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, Color32::WHITE);
    visuals.widgets.active.corner_radius = CornerRadius::same(5);

    visuals.widgets.open.bg_fill = BG_ELEVATED;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0, ACCENT_BLUE);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0, Color32::WHITE);
    visuals.widgets.open.corner_radius = CornerRadius::same(5);

    style.visuals = visuals;
    style.spacing.item_spacing = Vec2::new(8.0, 6.0);
    style.spacing.button_padding = Vec2::new(10.0, 6.0);
    style.spacing.interact_size = Vec2::new(40.0, 26.0);
    style.spacing.indent = 14.0;
    style.spacing.scroll.bar_width = 8.0;

    style
        .text_styles
        .insert(TextStyle::Heading, FontId::proportional(18.0));
    style
        .text_styles
        .insert(TextStyle::Body, FontId::proportional(13.5));
    style
        .text_styles
        .insert(TextStyle::Button, FontId::proportional(13.0));
    style
        .text_styles
        .insert(TextStyle::Small, FontId::proportional(11.5));
    style
        .text_styles
        .insert(TextStyle::Monospace, FontId::monospace(12.0));

    ctx.set_style_of(egui::Theme::Dark, style);
}

pub fn card_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(BG_PANEL)
        .stroke(Stroke::new(1.0, BORDER_HAIRLINE))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(12))
}

pub fn elevated_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(BG_SURFACE)
        .stroke(Stroke::new(1.0, BORDER_HAIRLINE))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(10))
}

pub fn vendor_color(group: CodecGroup) -> Color32 {
    match group {
        CodecGroup::Nvidia => GREEN,
        CodecGroup::Intel => ACCENT_BLUE_HOVER,
        CodecGroup::Amd => RED,
        CodecGroup::Vaapi => PURPLE,
        CodecGroup::Windows => ACCENT_CYAN,
        CodecGroup::Apple => Color32::from_rgb(209, 213, 219),
        CodecGroup::Cpu => TEXT_MUTED,
    }
}

pub fn section_label(ui: &mut egui::Ui, text: &str) {
    ui.label(
        egui::RichText::new(text.to_uppercase())
            .size(11.0)
            .strong()
            .color(TEXT_DIM),
    );
}

pub fn pill_badge(ui: &mut egui::Ui, text: &str, fg: Color32, bg: Color32, border: Color32) {
    egui::Frame::new()
        .fill(bg)
        .stroke(Stroke::new(1.0, border))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(7, 2))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).size(11.5).strong().color(fg));
        });
}

pub fn primary_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(egui::RichText::new(text).strong().color(Color32::WHITE))
        .fill(ACCENT_BLUE)
        .stroke(Stroke::new(1.0, ACCENT_BLUE_HOVER))
        .corner_radius(CornerRadius::same(5))
}

pub fn secondary_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(egui::RichText::new(text).color(TEXT_PRIMARY))
        .fill(BG_SURFACE)
        .stroke(Stroke::new(1.0, BORDER_STRONG))
        .corner_radius(CornerRadius::same(5))
}

pub fn danger_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(
        egui::RichText::new(text)
            .strong()
            .color(Color32::from_rgb(254, 202, 202)),
    )
    .fill(RED_BG)
    .stroke(Stroke::new(1.0, RED))
    .corner_radius(CornerRadius::same(5))
}

pub fn segmented_button(text: &str, active: bool) -> egui::Button<'_> {
    if active {
        egui::Button::new(egui::RichText::new(text).strong().color(Color32::WHITE))
            .fill(ACCENT_BG)
            .stroke(Stroke::new(1.0, ACCENT_BLUE))
            .corner_radius(CornerRadius::same(4))
    } else {
        egui::Button::new(egui::RichText::new(text).color(TEXT_MUTED))
            .fill(BG_SURFACE)
            .stroke(Stroke::new(1.0, BORDER_HAIRLINE))
            .corner_radius(CornerRadius::same(4))
    }
}

pub fn format_bytes(bytes: u64) -> String {
    if bytes == 0 {
        return "0 B".into();
    }
    const UNITS: &[&str] = &["B", "KB", "MB", "GB", "TB"];
    let mut val = bytes as f64;
    let mut idx = 0;
    while val >= 1024.0 && idx < UNITS.len() - 1 {
        val /= 1024.0;
        idx += 1;
    }
    if idx == 0 {
        format!("{bytes} B")
    } else {
        format!("{val:.2} {}", UNITS[idx])
    }
}

pub fn format_eta(sec: f64) -> String {
    if !sec.is_finite() || sec < 0.0 {
        return "—".into();
    }
    let s = sec.round() as u64;
    let h = s / 3600;
    let m = (s % 3600) / 60;
    let r = s % 60;
    if h > 0 {
        format!("{h}h {m}m")
    } else if m > 0 {
        format!("{m}m {r}s")
    } else {
        format!("{r}s")
    }
}
