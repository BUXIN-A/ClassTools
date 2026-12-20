//! 统一深色主题：颜色、圆角与字体注入。
//!
//! 模块界面应直接使用这里的常量，避免各自定义配色。

use egui::{Color32, Context, CornerRadius, Stroke};

use super::fonts::FontService;

/// 窗口背景色 `#18181E`。
pub const BACKGROUND: Color32 = Color32::from_rgb(0x18, 0x18, 0x1E);
/// 面板/卡片背景色 `#1E1E26`。
pub const PANEL: Color32 = Color32::from_rgb(0x1E, 0x1E, 0x26);
/// 强调色 `#3E5EF0`。
pub const ACCENT: Color32 = Color32::from_rgb(0x3E, 0x5E, 0xF0);
/// 主要文字色 `#E9E9F0`。
pub const TEXT: Color32 = Color32::from_rgb(0xE9, 0xE9, 0xF0);
/// 弱化文字色 `#8A8A96`。
pub const TEXT_WEAK: Color32 = Color32::from_rgb(0x8A, 0x8A, 0x96);
/// 禁用文字色。
pub const TEXT_DISABLED: Color32 = Color32::from_rgb(0x5A, 0x5A, 0x66);
/// 分隔线/描边色。
pub const BORDER: Color32 = Color32::from_rgb(0x2A, 0x2A, 0x34);
/// 悬停背景色。
pub const HOVER: Color32 = Color32::from_rgb(0x26, 0x26, 0x30);
/// 危险操作色（退出程序等不可撤销动作）`#C83A3A`。
pub const DANGER: Color32 = Color32::from_rgb(0xC8, 0x3A, 0x3A);
/// 圆角半径（逻辑像素）。
pub const CORNER_RADIUS: u8 = 10;

/// 应用深色主题（配色、圆角、间距）。
pub fn apply(ctx: &Context) {
    let mut style = (*ctx.style()).clone();
    let radius = CornerRadius::same(CORNER_RADIUS);

    {
        let visuals = &mut style.visuals;
        visuals.dark_mode = true;
        visuals.panel_fill = BACKGROUND;
        visuals.window_fill = PANEL;
        visuals.extreme_bg_color = BACKGROUND;
        visuals.faint_bg_color = PANEL;
        visuals.override_text_color = Some(TEXT);
        visuals.hyperlink_color = ACCENT;
        visuals.warn_fg_color = Color32::from_rgb(0xE8, 0xB3, 0x3D);
        visuals.error_fg_color = Color32::from_rgb(0xE8, 0x5C, 0x5C);
        visuals.window_corner_radius = radius;
        visuals.menu_corner_radius = radius;
        visuals.selection.bg_fill = ACCENT.gamma_multiply(0.55);
        visuals.selection.stroke = Stroke::new(1.0_f32, TEXT);

        visuals.widgets.noninteractive.bg_fill = PANEL;
        visuals.widgets.noninteractive.weak_bg_fill = PANEL;
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER);
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_WEAK);
        visuals.widgets.noninteractive.corner_radius = radius;

        visuals.widgets.inactive.bg_fill = PANEL;
        visuals.widgets.inactive.weak_bg_fill = PANEL;
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER);
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
        visuals.widgets.inactive.corner_radius = radius;

        visuals.widgets.hovered.bg_fill = HOVER;
        visuals.widgets.hovered.weak_bg_fill = HOVER;
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, ACCENT);
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT);
        visuals.widgets.hovered.corner_radius = radius;

        visuals.widgets.active.bg_fill = ACCENT;
        visuals.widgets.active.weak_bg_fill = ACCENT;
        visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT);
        visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
        visuals.widgets.active.corner_radius = radius;

        visuals.widgets.open.bg_fill = PANEL;
        visuals.widgets.open.weak_bg_fill = PANEL;
        visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, BORDER);
        visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, TEXT);
        visuals.widgets.open.corner_radius = radius;
    }

    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(10.0, 6.0);
    style.spacing.interact_size.y = 24.0;
    ctx.set_style(style);
}

/// 注入中文字体（由 [`FontService`] 提供系统与本地字体）。
pub fn apply_fonts(ctx: &Context, fonts: &FontService) {
    ctx.set_fonts(fonts.build_font_definitions());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_sets_dark_palette() {
        let ctx = Context::default();
        apply(&ctx);
        let visuals = ctx.style().visuals.clone();
        assert!(visuals.dark_mode);
        assert_eq!(visuals.panel_fill, BACKGROUND);
        assert_eq!(visuals.window_fill, PANEL);
        assert_eq!(visuals.widgets.active.bg_fill, ACCENT);
        assert_eq!(
            visuals.window_corner_radius,
            CornerRadius::same(CORNER_RADIUS)
        );
    }
}
