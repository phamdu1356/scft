//! Visual design tokens and dark/light `egui` theme setup for SCFT Rust Mirror.

use egui::{Color32, CornerRadius, FontFamily, FontId, Margin, Stroke, TextStyle, Visuals};

/// Semantic alert levels for in-app banners and notifications.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeKind {
    Info,
    Success,
    Warning,
    Error,
}

/// Complete color palette for dark or light mode.
#[derive(Debug, Clone, Copy)]
pub struct ThemePalette {
    pub dark: bool,
    pub panel_bg: Color32,
    pub top_bar_bg: Color32,
    pub card_bg: Color32,
    pub card_selected_bg: Color32,
    pub card_stroke: Color32,
    pub stage_bg: Color32,
    pub hud_bg: Color32,
    pub chip_bg: Color32,
    pub bezel_stroke: Color32,
    pub text_primary: Color32,
    pub text_muted: Color32,
    pub accent: Color32,
    pub danger: Color32,
    pub success: Color32,
    pub warning: Color32,
}

impl ThemePalette {
    pub fn for_mode(dark: bool) -> Self {
        if dark { Self::dark() } else { Self::light() }
    }

    pub fn dark() -> Self {
        Self {
            dark: true,
            panel_bg: Color32::from_rgb(20, 25, 34),
            top_bar_bg: Color32::from_rgb(16, 21, 29),
            card_bg: Color32::from_rgb(27, 34, 46),
            card_selected_bg: Color32::from_rgb(31, 46, 71),
            card_stroke: Color32::from_rgb(44, 55, 74),
            stage_bg: Color32::from_rgb(11, 15, 22),
            hud_bg: Color32::from_rgb(16, 21, 29),
            chip_bg: Color32::from_rgb(30, 38, 52),
            bezel_stroke: Color32::from_rgb(56, 68, 90),
            text_primary: Color32::from_rgb(236, 242, 250),
            text_muted: Color32::from_rgb(148, 163, 184),
            accent: Color32::from_rgb(59, 130, 246),
            danger: Color32::from_rgb(220, 68, 68),
            success: Color32::from_rgb(34, 197, 94),
            warning: Color32::from_rgb(245, 158, 11),
        }
    }

    pub fn light() -> Self {
        Self {
            dark: false,
            panel_bg: Color32::from_rgb(246, 248, 252),
            top_bar_bg: Color32::from_rgb(255, 255, 255),
            card_bg: Color32::from_rgb(255, 255, 255),
            card_selected_bg: Color32::from_rgb(235, 243, 255),
            card_stroke: Color32::from_rgb(218, 225, 236),
            stage_bg: Color32::from_rgb(232, 237, 244),
            hud_bg: Color32::from_rgb(255, 255, 255),
            chip_bg: Color32::from_rgb(238, 242, 248),
            bezel_stroke: Color32::from_rgb(196, 206, 222),
            text_primary: Color32::from_rgb(15, 23, 42),
            text_muted: Color32::from_rgb(100, 116, 139),
            accent: Color32::from_rgb(37, 99, 235),
            danger: Color32::from_rgb(220, 38, 38),
            success: Color32::from_rgb(22, 163, 74),
            warning: Color32::from_rgb(217, 119, 6),
        }
    }

    /// Returns `(background, border, foreground)` colors for a notice banner.
    pub fn notice_colors(&self, kind: NoticeKind) -> (Color32, Color32, Color32) {
        if self.dark {
            match kind {
                NoticeKind::Info => (
                    Color32::from_rgb(21, 41, 61),
                    Color32::from_rgb(56, 129, 189),
                    Color32::from_rgb(186, 230, 253),
                ),
                NoticeKind::Success => (
                    Color32::from_rgb(19, 46, 35),
                    Color32::from_rgb(34, 150, 88),
                    Color32::from_rgb(167, 243, 208),
                ),
                NoticeKind::Warning => (
                    Color32::from_rgb(54, 41, 18),
                    Color32::from_rgb(196, 134, 24),
                    Color32::from_rgb(253, 230, 138),
                ),
                NoticeKind::Error => (
                    Color32::from_rgb(59, 25, 29),
                    Color32::from_rgb(196, 68, 72),
                    Color32::from_rgb(254, 202, 202),
                ),
            }
        } else {
            match kind {
                NoticeKind::Info => (
                    Color32::from_rgb(239, 246, 255),
                    Color32::from_rgb(147, 197, 253),
                    Color32::from_rgb(30, 64, 175),
                ),
                NoticeKind::Success => (
                    Color32::from_rgb(236, 253, 245),
                    Color32::from_rgb(110, 231, 183),
                    Color32::from_rgb(6, 95, 70),
                ),
                NoticeKind::Warning => (
                    Color32::from_rgb(255, 251, 235),
                    Color32::from_rgb(252, 211, 77),
                    Color32::from_rgb(146, 64, 14),
                ),
                NoticeKind::Error => (
                    Color32::from_rgb(254, 242, 242),
                    Color32::from_rgb(252, 165, 165),
                    Color32::from_rgb(153, 27, 27),
                ),
            }
        }
    }

    pub fn card_frame(&self) -> egui::Frame {
        egui::Frame::new()
            .fill(self.card_bg)
            .stroke(Stroke::new(1.0_f32, self.card_stroke))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(12))
    }

    pub fn chip_frame(&self) -> egui::Frame {
        egui::Frame::new()
            .fill(self.chip_bg)
            .stroke(Stroke::new(1.0_f32, self.card_stroke))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(8, 3))
    }
}

/// Applies typography, spacing, corner radii, and colors to the global `egui::Context`.
pub fn apply_theme(ctx: &egui::Context, dark: bool) {
    let p = ThemePalette::for_mode(dark);
    let mut style = (*ctx.style()).clone();

    style.text_styles.insert(
        TextStyle::Heading,
        FontId::new(18.5, FontFamily::Proportional),
    );
    style
        .text_styles
        .insert(TextStyle::Body, FontId::new(13.5, FontFamily::Proportional));
    style.text_styles.insert(
        TextStyle::Button,
        FontId::new(13.5, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Small,
        FontId::new(11.5, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Monospace,
        FontId::new(12.5, FontFamily::Monospace),
    );

    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(10.0, 6.0);
    style.spacing.combo_height = 220.0;

    let mut visuals = if dark { Visuals::dark() } else { Visuals::light() };
    visuals.panel_fill = p.panel_bg;
    visuals.window_fill = p.card_bg;
    visuals.extreme_bg_color = if dark {
        Color32::from_rgb(15, 20, 28)
    } else {
        Color32::from_rgb(241, 245, 249)
    };
    visuals.faint_bg_color = p.chip_bg;
    visuals.override_text_color = Some(p.text_primary);
    visuals.window_corner_radius = CornerRadius::same(10);
    visuals.menu_corner_radius = CornerRadius::same(8);

    visuals.selection.bg_fill = p.accent;
    visuals.selection.stroke = Stroke::new(1.0_f32, Color32::WHITE);

    visuals.widgets.noninteractive.bg_fill = p.card_bg;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.card_stroke);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(7);

    visuals.widgets.inactive.bg_fill = if dark {
        Color32::from_rgb(35, 44, 60)
    } else {
        Color32::from_rgb(241, 245, 249)
    };
    visuals.widgets.inactive.weak_bg_fill = visuals.widgets.inactive.bg_fill;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, p.card_stroke);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(7);

    visuals.widgets.hovered.bg_fill = if dark {
        Color32::from_rgb(47, 60, 82)
    } else {
        Color32::from_rgb(226, 232, 240)
    };
    visuals.widgets.hovered.weak_bg_fill = visuals.widgets.hovered.bg_fill;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, p.accent);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(7);

    visuals.widgets.active.bg_fill = p.accent;
    visuals.widgets.active.weak_bg_fill = p.accent;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, p.accent);
    visuals.widgets.active.corner_radius = CornerRadius::same(7);

    style.visuals = visuals;
    ctx.set_style(style);
}
