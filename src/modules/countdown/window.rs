//! 倒计时浮窗：透明无边框、九宫格锚点定位、拖动反算偏移与尺寸自适应。
//!
//! 绘制约定：
//! - 视口完全透明，仅填充以配置背景色绘制的矩形；圆角由原生窗口区域
//!   （`core::window::apply_rounded_region`）裁剪，圆角外直接透出桌面，避免黑底；
//! - 文本按逻辑像素排版（egui 的 points 已含系统缩放），100% 与 150% DPI 下尺寸一致；
//! - 位置统一按“锚点 + 偏移”计算，单位为 points；工作区由 `core::window` 提供物理像素，
//!   这里按 `pixels_per_point` 换算后使用，避免高 DPI 下偏出屏幕。

use egui::{
    Align2, Color32, Context, CornerRadius, FontFamily, FontId, Painter, Pos2, Rect, Sense, Vec2,
    ViewportCommand, pos2, vec2,
};

use crate::core::window::{
    anchor_pos, apply_rounded_region, clamp_to_work_area, primary_work_area,
};
use crate::ui::floating::{self, FloatingWindow};
use crate::ui::widgets;

use super::config::CountdownConfig;

/// 视口唯一标识。
const VIEWPORT_ID: &str = "countdown.main";
/// 窗口标题（不在任务栏显示，仅作标识）。
const WINDOW_TITLE: &str = "倒计时";
/// 倒计时文本使用的命名字体族。
const FAMILY_MAIN: &str = "countdown";
/// 一言文本使用的命名字体族。
const FAMILY_HITOKOTO: &str = "hitokoto";

/// 窗口内边距。
const PADDING: f32 = 16.0;
/// 最小宽度。
const MIN_WIDTH: f32 = 200.0;
/// 最小高度。
const MIN_HEIGHT: f32 = 60.0;
/// 标题与倒计时之间的间距。
const TITLE_GAP: f32 = 6.0;
/// 倒计时与一言之间的间距。
const HITOKOTO_GAP: f32 = 10.0;
/// 一言区域按两行高度预留。
const HITOKOTO_LINES: f32 = 2.0;
/// 行高系数（字号 → 行高）。
const LINE_HEIGHT: f32 = 1.35;
/// 近似加粗的水平位移。
const BOLD_OFFSET: f32 = 0.7;
/// 一言最小字号。
const MIN_HITOKOTO_FONT: f32 = 10.0;
/// 窗口相对工作区保留的边距。
const WORK_AREA_MARGIN: f32 = 16.0;

/// 窗口内需要绘制的文本。
pub struct WindowText<'a> {
    /// 标题（可为空）。
    pub title: &'a str,
    /// 剩余时间大字。
    pub main: &'a str,
    /// 一言句子（可为空）。
    pub hitokoto: &'a str,
    /// 一言透明度（0~1）。
    pub hitokoto_alpha: f32,
}

/// 倒计时窗口。
#[derive(Default)]
pub struct CountdownWindow {
    /// 是否正在拖动（已向系统发送开始拖动命令）。
    dragging: bool,
}

impl CountdownWindow {
    /// 复位拖动状态（模块停止或重新启动时调用）。
    pub fn reset(&mut self) {
        self.dragging = false;
    }

    /// 绘制窗口；返回拖动结束后的新偏移 `(offset_x, offset_y)`。
    pub fn show(
        &mut self,
        ctx: &Context,
        cfg: &CountdownConfig,
        text: &WindowText<'_>,
    ) -> Option<(i32, i32)> {
        let ppp = ctx.pixels_per_point().max(0.5);
        let work = work_area_points(ppp);
        let layout = TextLayout::measure(ctx, cfg, text.title, text.main);
        let size = layout.window_size(cfg, work);
        let position = clamp_to_work_area(
            anchor_pos(&cfg.anchor, (cfg.offset_x, cfg.offset_y), size, work),
            size,
            work,
        );

        // 视口描述每帧重建：egui 只在字段变化时下发调整命令，
        // 因此尺寸、位置、置顶状态修改后即时生效，且不会与用户拖动冲突。
        let spec = FloatingWindow::new(VIEWPORT_ID, WINDOW_TITLE, size)
            .transparent(true)
            .decorations(false)
            .resizable(false)
            .taskbar(false)
            .always_on_top(cfg.topmost)
            .position(position);

        let mut offset = None;
        floating::show(ctx, &spec, |ctx, ui| {
            offset = self.draw(ctx, ui, cfg, &layout, text);
        });
        offset
    }

    /// 绘制窗口内容并处理拖动。
    fn draw(
        &mut self,
        ctx: &Context,
        ui: &mut egui::Ui,
        cfg: &CountdownConfig,
        layout: &TextLayout,
        text: &WindowText<'_>,
    ) -> Option<(i32, i32)> {
        let rect = ui.max_rect();
        let painter = ui.painter();
        let radius = corner_radius(cfg, rect.height());
        // 圆角由原生窗口区域裁剪（见 `core::window::apply_rounded_region`），
        // 背景填满整个矩形，避免 egui 抗锯齿边缘在黑底上留下暗边。
        apply_rounded_region(ctx, WINDOW_TITLE, f32::from(radius));
        painter.rect_filled(
            rect,
            CornerRadius::ZERO,
            widgets::parse_color(&cfg.background),
        );

        let text_color = widgets::parse_color(&cfg.text_color);
        let title_color = text_color.gamma_multiply(0.87);
        let hitokoto_color = text_color.gamma_multiply(0.88 * text.hitokoto_alpha.clamp(0.0, 1.0));

        let center_x = rect.center().x;
        let mut y = rect.top() + PADDING;
        if layout.title_size.y > 0.0 {
            paint_text(
                painter,
                pos2(center_x, y),
                Align2::CENTER_TOP,
                text.title,
                layout.title_font.clone(),
                title_color,
                false,
            );
            y += layout.title_size.y + TITLE_GAP;
        }
        paint_text(
            painter,
            pos2(center_x, y),
            Align2::CENTER_TOP,
            text.main,
            layout.main_font.clone(),
            text_color,
            true,
        );
        y += layout.main_size.y + HITOKOTO_GAP;

        let area = Rect::from_min_max(
            pos2(rect.left() + PADDING, y),
            pos2(rect.right() - PADDING, rect.bottom() - PADDING),
        );
        paint_hitokoto(
            painter,
            area,
            text.hitokoto,
            family(ctx, FAMILY_HITOKOTO),
            layout.hitokoto_font_size,
            hitokoto_color,
            cfg.hitokoto.bold,
        );

        // 整窗可拖动：内容全部为绘制文本，没有其他可交互控件
        let response = ui.interact(
            rect,
            egui::Id::new("countdown.drag"),
            Sense::click_and_drag(),
        );
        if response.drag_started() {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            self.dragging = true;
        }
        if self.dragging && drag_finished(ctx, &response) {
            self.dragging = false;
            return self.finish_drag(ctx, cfg);
        }
        None
    }

    /// 拖动结束：把窗口实际位置反算为“锚点 + 偏移”，配置不会被拖动破坏。
    fn finish_drag(&self, ctx: &Context, cfg: &CountdownConfig) -> Option<(i32, i32)> {
        let outer = ctx.input(|input| input.viewport().outer_rect)?;
        let ppp = ctx.pixels_per_point().max(0.5);
        let work = work_area_points(ppp);
        Some(reverse_offset(&cfg.anchor, outer, work))
    }
}

/// 由窗口实际矩形反算偏移：锚点保持不变，窗口左上角减去锚点基准位置。
fn reverse_offset(anchor: &str, outer: Rect, work: Rect) -> (i32, i32) {
    let base = anchor_pos(anchor, (0, 0), outer.size(), work);
    (
        (outer.min.x - base.x).round() as i32,
        (outer.min.y - base.y).round() as i32,
    )
}

/// 拖动是否结束。
///
/// 系统拖动由 `StartDrag` 交给窗口管理器执行，期间不产生普通拖拽事件，
/// 松开鼠标后事件可能不会回传给 egui，因此同时检查“指针已无按键按下”。
fn drag_finished(ctx: &Context, response: &egui::Response) -> bool {
    response.drag_stopped()
        || ctx.input(|input| input.pointer.any_released() || !input.pointer.any_down())
}

/// 文本字体与测量结果（每帧计算一次，避免布局与绘制字号不一致）。
struct TextLayout {
    title_font: FontId,
    title_size: Vec2,
    main_font: FontId,
    main_size: Vec2,
    hitokoto_font_size: f32,
}

impl TextLayout {
    fn measure(ctx: &Context, cfg: &CountdownConfig, title: &str, main_text: &str) -> Self {
        let main_px = cfg.font_size.clamp(8, 200) as f32;
        let title_px = (main_px * 4.0 / 9.0).max(12.0);
        let hitokoto_font_size = (main_px / 2.0).max(11.0);

        let main_family = family(ctx, FAMILY_MAIN);
        let main_font = FontId::new(main_px, main_family.clone());
        let title_font = FontId::new(title_px, main_family);
        let main_size = measure_text(ctx, &main_font, main_text);
        let title_size = if title.trim().is_empty() {
            Vec2::ZERO
        } else {
            measure_text(ctx, &title_font, title)
        };

        Self {
            title_font,
            title_size,
            main_font,
            main_size,
            hitokoto_font_size,
        }
    }

    /// 按尺寸模式计算窗口大小，并限制在工作区内。
    fn window_size(&self, cfg: &CountdownConfig, work: Rect) -> Vec2 {
        let title_height = if self.title_size.y > 0.0 {
            self.title_size.y + TITLE_GAP
        } else {
            0.0
        };
        let hitokoto_height = self.hitokoto_font_size * LINE_HEIGHT * HITOKOTO_LINES + HITOKOTO_GAP;
        let content_height =
            (PADDING * 2.0 + title_height + self.main_size.y + hitokoto_height).max(MIN_HEIGHT);
        let content_width =
            (self.main_size.x.max(self.title_size.x) + PADDING * 2.0).max(MIN_WIDTH);

        let size = match cfg.size_mode.as_str() {
            "custom" => vec2(cfg.width as f32, cfg.height as f32),
            "auto-height" => vec2(cfg.width as f32, content_height),
            _ => vec2(content_width, content_height),
        };
        let size = vec2(size.x.max(MIN_WIDTH), size.y.max(MIN_HEIGHT));
        let max_width = (work.width() - WORK_AREA_MARGIN).max(MIN_WIDTH);
        let max_height = (work.height() - WORK_AREA_MARGIN).max(MIN_HEIGHT);
        vec2(size.x.min(max_width), size.y.min(max_height))
    }
}

/// 逻辑像素下的一行文本尺寸。
fn measure_text(ctx: &Context, font: &FontId, text: &str) -> Vec2 {
    if text.is_empty() {
        return Vec2::ZERO;
    }
    ctx.fonts(|fonts| {
        fonts
            .layout_no_wrap(text.to_owned(), font.clone(), Color32::WHITE)
            .size()
    })
}

/// 取命名字体族；未绑定时回退默认比例字体，避免 egui 因缺少字体族 panic。
fn family(ctx: &Context, name: &str) -> FontFamily {
    let family = FontFamily::Name(name.into());
    let bound = ctx.fonts(|fonts| fonts.families().contains(&family));
    if bound {
        family
    } else {
        FontFamily::Proportional
    }
}

/// 绘制单行文本；`bold` 以微小水平位移叠加近似加粗（egui 无合成粗体）。
fn paint_text(
    painter: &Painter,
    pos: Pos2,
    align: Align2,
    text: &str,
    font: FontId,
    color: Color32,
    bold: bool,
) {
    if text.is_empty() {
        return;
    }
    if bold {
        painter.text(
            pos + vec2(BOLD_OFFSET, 0.0),
            align,
            text,
            font.clone(),
            color,
        );
    }
    painter.text(pos, align, text, font, color);
}

/// 绘制一言：区域内自动换行并垂直居中，放不下时逐级缩小字号。
fn paint_hitokoto(
    painter: &Painter,
    area: Rect,
    text: &str,
    family: FontFamily,
    base_size: f32,
    color: Color32,
    bold: bool,
) {
    if text.is_empty() || area.width() <= 1.0 || area.height() <= 1.0 {
        return;
    }

    let mut size = base_size.max(MIN_HITOKOTO_FONT);
    let mut galley = painter.layout(
        text.to_owned(),
        FontId::new(size, family.clone()),
        color,
        area.width(),
    );
    while galley.size().y > area.height() && size > MIN_HITOKOTO_FONT {
        size = (size - 1.0).max(MIN_HITOKOTO_FONT);
        galley = painter.layout(
            text.to_owned(),
            FontId::new(size, family.clone()),
            color,
            area.width(),
        );
    }

    let pos = pos2(
        area.center().x - galley.size().x * 0.5,
        area.center().y - galley.size().y * 0.5,
    );
    if bold {
        painter.galley(pos + vec2(BOLD_OFFSET, 0.0), galley.clone(), color);
    }
    painter.galley(pos, galley, color);
}

/// 圆角：`-1` 取高度一半（胶囊），其余限制在 0~60。
fn corner_radius(cfg: &CountdownConfig, height: f32) -> u8 {
    let radius = if cfg.radius < 0 {
        (height * 0.5).clamp(0.0, 255.0)
    } else {
        (cfg.radius as f32).clamp(0.0, 60.0)
    };
    radius.round() as u8
}

/// 主显示器工作区（逻辑像素 points）。
fn work_area_points(ppp: f32) -> Rect {
    let physical = primary_work_area();
    let min = pos2(physical.left() / ppp, physical.top() / ppp);
    let max = pos2(physical.right() / ppp, physical.bottom() / ppp);
    if max.x > min.x && max.y > min.y {
        Rect::from_min_max(min, max)
    } else {
        Rect::from_min_max(Pos2::ZERO, pos2(1920.0, 1080.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capsule_radius_uses_half_height() {
        let cfg = CountdownConfig::default();
        assert_eq!(corner_radius(&cfg, 110.0), 55);
        assert_eq!(corner_radius(&cfg, 39.0), 20);
    }

    #[test]
    fn custom_radius_is_clamped() {
        let cfg = CountdownConfig {
            radius: 24,
            ..CountdownConfig::default()
        };
        assert_eq!(corner_radius(&cfg, 110.0), 24);
        let cfg = CountdownConfig {
            radius: 200,
            ..CountdownConfig::default()
        };
        assert_eq!(corner_radius(&cfg, 110.0), 60);
        let cfg = CountdownConfig {
            radius: 0,
            ..CountdownConfig::default()
        };
        assert_eq!(corner_radius(&cfg, 110.0), 0);
    }

    #[test]
    fn auto_fit_size_follows_content() {
        let layout = TextLayout {
            title_font: FontId::new(16.0, FontFamily::Proportional),
            title_size: Vec2::new(120.0, 20.0),
            main_font: FontId::new(36.0, FontFamily::Proportional),
            main_size: Vec2::new(260.0, 44.0),
            hitokoto_font_size: 18.0,
        };
        let cfg = CountdownConfig::default();
        let work = Rect::from_min_size(Pos2::ZERO, vec2(1920.0, 1080.0));
        let size = layout.window_size(&cfg, work);
        assert!(size.x >= MIN_WIDTH);
        assert!((size.x - (260.0 + PADDING * 2.0)).abs() < 0.1, "宽度随文本");
        assert!(size.y > 44.0 && size.y < 200.0, "高度随内容：{}", size.y);
    }

    #[test]
    fn reversed_offset_roundtrips_position() {
        let work = Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 800.0));
        let size = vec2(200.0, 100.0);
        let outer = Rect::from_min_size(pos2(500.0, 300.0), size);

        for anchor in ["top-left", "top-center", "center", "bottom-right"] {
            let offset = reverse_offset(anchor, outer, work);
            assert_eq!(
                anchor_pos(anchor, offset, size, work),
                outer.min,
                "锚点 {anchor} 反算后应还原位置"
            );
        }

        // 右下角锚点：基准为 (800, 700)，偏移为 (-300, -400)
        assert_eq!(reverse_offset("bottom-right", outer, work), (-300, -400));
    }

    #[test]
    fn size_modes_respect_config() {
        let layout = TextLayout {
            title_font: FontId::new(16.0, FontFamily::Proportional),
            title_size: Vec2::new(10.0, 10.0),
            main_font: FontId::new(36.0, FontFamily::Proportional),
            main_size: Vec2::new(100.0, 40.0),
            hitokoto_font_size: 18.0,
        };
        let work = Rect::from_min_size(Pos2::ZERO, vec2(1920.0, 1080.0));
        let mut cfg = CountdownConfig {
            size_mode: "custom".to_string(),
            width: 700,
            height: 150,
            ..CountdownConfig::default()
        };
        assert_eq!(layout.window_size(&cfg, work), vec2(700.0, 150.0));

        cfg.size_mode = "auto-height".to_string();
        let size = layout.window_size(&cfg, work);
        assert_eq!(size.x, 700.0);
        assert_ne!(size.y, 150.0);

        // 目标尺寸超过工作区时收缩，避免窗口溢出屏幕
        cfg.size_mode = "custom".to_string();
        cfg.width = 4000;
        cfg.height = 3000;
        let small = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let size = layout.window_size(&cfg, small);
        assert_eq!(size, vec2(784.0, 584.0));
    }
}
