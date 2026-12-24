//! 统一深色主题：颜色、圆角与字体注入。
//!
//! 模块界面应直接使用这里的常量，避免各自定义配色。
//! [`apply`] 会强制深色主题，并把同一份深色样式同时写入 dark 与 light 两套样式，
//! 因此无论系统是浅色还是在运行中切换主题，内置控件与自绘界面都保持一致。

use egui::style::{HandleShape, ScrollStyle};
use egui::{
    Color32, Context, CornerRadius, Margin, Shadow, Stroke, Style, ThemePreference, Visuals, vec2,
};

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

/// 输入类控件（文本输入框、滚动条背景等）的底色，比窗口背景更深以形成内凹感。
pub(crate) const INPUT_BG: Color32 = Color32::from_rgb(0x14, 0x14, 0x1B);
/// 普通控件（次要按钮、下拉按钮、复选框、滑块轨道等）的静止底色。
pub(crate) const CONTROL: Color32 = Color32::from_rgb(0x24, 0x24, 0x2E);
/// 普通控件的悬停底色。
pub(crate) const CONTROL_HOVER: Color32 = Color32::from_rgb(0x2D, 0x2D, 0x3A);
/// 普通控件的按下底色。
pub(crate) const CONTROL_ACTIVE: Color32 = Color32::from_rgb(0x1F, 0x1F, 0x28);
/// 强调色悬停态（同色系提亮）。
pub(crate) const ACCENT_HOVER: Color32 = Color32::from_rgb(0x56, 0x76, 0xF8);
/// 强调色按下态（同色系压暗）。
pub(crate) const ACCENT_ACTIVE: Color32 = Color32::from_rgb(0x31, 0x4D, 0xD6);
/// 危险色悬停态。
pub(crate) const DANGER_HOVER: Color32 = Color32::from_rgb(0xDD, 0x4B, 0x4B);
/// 危险色按下态。
pub(crate) const DANGER_ACTIVE: Color32 = Color32::from_rgb(0xA9, 0x2D, 0x2D);
/// 等宽/代码块背景色。
pub(crate) const CODE_BG: Color32 = Color32::from_rgb(0x23, 0x23, 0x2C);
/// 斑马纹等微弱背景色。
pub(crate) const FAINT: Color32 = Color32::from_rgb(0x1B, 0x1B, 0x23);
/// 超链接色（强调色同色系，略提亮以保证深色背景上的对比度）。
pub(crate) const LINK: Color32 = Color32::from_rgb(0x7C, 0x93, 0xFF);
/// 警告色。
pub(crate) const WARN: Color32 = Color32::from_rgb(0xE8, 0xB3, 0x3D);
/// 错误色。
pub(crate) const ERROR: Color32 = Color32::from_rgb(0xE8, 0x5C, 0x5C);

/// 控件圆角（逻辑像素）：比卡片圆角略小，保持层次。
const CONTROL_RADIUS: u8 = 8;
/// 菜单/弹层圆角（逻辑像素）。
const MENU_RADIUS: u8 = 10;

/// 应用深色主题（配色、圆角、间距）。
///
/// 强制 `ThemePreference::Dark`，并把同一份深色样式写入 dark 与 light 两套样式：
/// egui 的内置控件（TextEdit、ComboBox、Slider、DragValue、ScrollArea、菜单、弹窗）
/// 都从当前主题样式取色，只改当前主题会在系统浅色主题下回落到默认浅色配色，
/// 造成深浅混杂。
pub fn apply(ctx: &Context) {
    ctx.set_theme(ThemePreference::Dark);
    ctx.all_styles_mut(apply_dark_style);
}

/// 把完整深色样式写入 `style`（dark 与 light 两套共用，保证系统主题变化时一致）。
fn apply_dark_style(style: &mut Style) {
    style.visuals = dark_visuals();

    style.spacing.item_spacing = vec2(10.0, 8.0);
    style.spacing.button_padding = vec2(12.0, 6.0);
    style.spacing.interact_size = vec2(40.0, 26.0);
    // 复选框 / 单选按钮图标尺寸
    style.spacing.icon_width = 16.0;
    style.spacing.icon_width_inner = 9.0;
    style.spacing.icon_spacing = 6.0;
    style.spacing.slider_width = 140.0;
    style.spacing.slider_rail_height = 6.0;
    style.spacing.combo_width = 120.0;
    style.spacing.combo_height = 260.0;
    style.spacing.window_margin = Margin::same(10);
    // 菜单、弹层与提示气泡共用的内边距
    style.spacing.menu_margin = Margin::same(6);
    style.spacing.menu_spacing = 4.0;
    style.spacing.tooltip_width = 360.0;
    style.spacing.scroll = dark_scroll_style();
}

/// 完整深色 visuals：以 egui 深色默认为底，再逐项覆盖为本项目配色。
///
/// 从 `Visuals::dark()` 起步可保证 light 样式里所有字段（包括默认浅色光标、
/// 阴影等）都被彻底替换，而不是残留默认浅色值。
fn dark_visuals() -> Visuals {
    let mut visuals = Visuals::dark();
    let radius = CornerRadius::same(CORNER_RADIUS);
    let control = CornerRadius::same(CONTROL_RADIUS);

    visuals.dark_mode = true;
    visuals.override_text_color = Some(TEXT);
    visuals.weak_text_color = Some(TEXT_WEAK);

    visuals.panel_fill = BACKGROUND;
    visuals.window_fill = PANEL;
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.window_corner_radius = radius;
    visuals.window_shadow = Shadow {
        offset: [0, 10],
        blur: 28,
        spread: 0,
        color: Color32::from_black_alpha(150),
    };
    visuals.window_highlight_topmost = false;

    visuals.menu_corner_radius = CornerRadius::same(MENU_RADIUS);
    visuals.popup_shadow = Shadow {
        offset: [0, 6],
        blur: 18,
        spread: 0,
        color: Color32::from_black_alpha(130),
    };

    visuals.extreme_bg_color = INPUT_BG;
    visuals.text_edit_bg_color = Some(INPUT_BG);
    visuals.code_bg_color = CODE_BG;
    visuals.faint_bg_color = FAINT;

    visuals.hyperlink_color = LINK;
    visuals.warn_fg_color = WARN;
    visuals.error_fg_color = ERROR;
    visuals.selection.bg_fill = ACCENT.gamma_multiply(0.55);
    visuals.selection.stroke = Stroke::new(1.0_f32, TEXT);

    // 滑块：左侧已填充部分用强调色浅色，手柄统一圆形
    visuals.slider_trailing_fill = true;
    visuals.handle_shape = HandleShape::Circle;

    let widgets = &mut visuals.widgets;
    widgets.noninteractive.bg_fill = PANEL;
    widgets.noninteractive.weak_bg_fill = PANEL;
    widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_WEAK);
    widgets.noninteractive.corner_radius = radius;
    widgets.noninteractive.expansion = 0.0;

    widgets.inactive.bg_fill = CONTROL;
    widgets.inactive.weak_bg_fill = CONTROL;
    widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    widgets.inactive.corner_radius = control;
    widgets.inactive.expansion = 0.0;

    widgets.hovered.bg_fill = CONTROL_HOVER;
    widgets.hovered.weak_bg_fill = CONTROL_HOVER;
    widgets.hovered.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT);
    widgets.hovered.corner_radius = control;
    widgets.hovered.expansion = 0.0;

    widgets.active.bg_fill = ACCENT;
    widgets.active.weak_bg_fill = ACCENT;
    widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT_ACTIVE);
    widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    widgets.active.corner_radius = control;
    widgets.active.expansion = 0.0;

    widgets.open.bg_fill = CONTROL_HOVER;
    widgets.open.weak_bg_fill = CONTROL_HOVER;
    widgets.open.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    widgets.open.fg_stroke = Stroke::new(1.0_f32, TEXT);
    widgets.open.corner_radius = control;
    widgets.open.expansion = 0.0;

    visuals
}

/// 细圆角滚动条：浮于内容之上，静止时显示淡细条，悬停展开并提亮。
///
/// 手柄颜色取控件前景区（`TEXT`），通过透明度区分静止 / 悬停 / 拖动，
/// 圆角沿用控件圆角形成胶囊形。
fn dark_scroll_style() -> ScrollStyle {
    ScrollStyle {
        floating: true,
        bar_width: 8.0,
        handle_min_length: 24.0,
        bar_inner_margin: 4.0,
        bar_outer_margin: 0.0,
        floating_width: 4.0,
        floating_allocated_width: 0.0,
        foreground_color: true,
        dormant_background_opacity: 0.0,
        active_background_opacity: 0.0,
        interact_background_opacity: 0.0,
        dormant_handle_opacity: 0.35,
        active_handle_opacity: 0.55,
        interact_handle_opacity: 0.9,
    }
}

/// 注入中文字体（由 [`FontService`] 提供系统与本地字体）。
pub fn apply_fonts(ctx: &Context, fonts: &FontService) {
    ctx.set_fonts(fonts.build_font_definitions());
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Theme;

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

    #[test]
    fn apply_forces_dark_theme_on_both_styles() {
        let ctx = Context::default();
        apply(&ctx);
        assert_eq!(ctx.theme(), Theme::Dark);

        for theme in [Theme::Dark, Theme::Light] {
            let style = ctx.style_of(theme);
            let visuals = &style.visuals;
            assert!(visuals.dark_mode, "{theme:?} 样式应为深色");
            assert_eq!(visuals.panel_fill, BACKGROUND, "{theme:?} 面板底色");
            assert_eq!(visuals.window_fill, PANEL, "{theme:?} 窗口底色");
            assert_eq!(
                visuals.widgets.active.bg_fill, ACCENT,
                "{theme:?} 激活控件应使用强调色"
            );
        }
    }

    #[test]
    fn apply_keeps_dark_when_system_reports_light() {
        let ctx = Context::default();
        apply(&ctx);
        // 模拟浅色系统主题输入：主题偏好已固定为深色，不应回落到浅色样式
        let input = egui::RawInput {
            system_theme: Some(Theme::Light),
            ..Default::default()
        };
        let _ = ctx.run(input, |_| {});
        assert_eq!(ctx.theme(), Theme::Dark);
        assert!(ctx.style().visuals.dark_mode);
        assert_eq!(ctx.style().visuals.panel_fill, BACKGROUND);
    }
}
