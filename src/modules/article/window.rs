//! 一文浮窗：透明无边框、九宫格锚点定位、拖动反算偏移与三种尺寸模式。
//!
//! 绘制约定（与倒计时窗口保持一致）：
//! - 视口完全透明，只填充以配置背景色绘制的矩形；圆角由原生窗口区域
//!   （`core::window::apply_rounded_region`）按 `radius` 裁剪，圆角外直接透出桌面；
//! - 文本按逻辑像素排版（egui 的 points 已含系统缩放），高 DPI 下尺寸一致；
//! - 位置统一按“锚点 + 偏移”计算，工作区由 `core::window` 提供物理像素，
//!   这里按 `pixels_per_point` 换算后使用，避免高 DPI 下偏出屏幕；
//! - 尺寸模式：固定宽自适应高、完全自适应（宽度上限为工作区 80%）、自定义（超出裁剪）。

use std::sync::Arc;

use egui::{
    Context, CornerRadius, FontFamily, FontId, Galley, Rect, Sense, Vec2, ViewportCommand, pos2,
    vec2,
};

use crate::core::window::{
    anchor_pos, apply_rounded_region, clamp_to_work_area, primary_work_area,
};
use crate::ui::floating::{self, FloatingWindow};
use crate::ui::widgets;

use super::config::ArticleConfig;

/// 视口唯一标识。
const VIEWPORT_ID: &str = "article.main";
/// 窗口标题（不在任务栏显示，仅作标识）。
const WINDOW_TITLE: &str = "一文";
/// 正文使用的命名字体族。
const FAMILY_ARTICLE: &str = "article";
/// 正文水平内边距（与旧版一致）。
const PAD_X: f32 = 22.0;
/// 正文垂直内边距（与旧版一致）。
const PAD_Y: f32 = 20.0;
/// 最小窗口宽度。
const MIN_WIDTH: f32 = 200.0;
/// 最小窗口高度。
const MIN_HEIGHT: f32 = 120.0;
/// 完全自适应模式下宽度占工作区的最大比例。
const MAX_FIT_WIDTH_RATIO: f32 = 0.8;
/// 窗口相对工作区保留的边距。
const WORK_AREA_MARGIN: f32 = 16.0;

/// 一文窗口。
#[derive(Default)]
pub struct ArticleWindow {
    /// 是否正在拖动（已向系统发送开始拖动命令）。
    dragging: bool,
}

impl ArticleWindow {
    /// 复位拖动状态（模块停止或重新启动时调用）。
    pub fn reset(&mut self) {
        self.dragging = false;
    }

    /// 绘制窗口；返回拖动结束后的新偏移 `(offset_x, offset_y)`。
    pub fn show(&mut self, ctx: &Context, cfg: &ArticleConfig, text: &str) -> Option<(i32, i32)> {
        let ppp = ctx.pixels_per_point().max(0.5);
        let work = work_area_points(ppp);
        let layout = TextLayout::measure(ctx, cfg, text, work);
        let position = clamp_to_work_area(
            anchor_pos(&cfg.anchor, (cfg.offset_x, cfg.offset_y), layout.size, work),
            layout.size,
            work,
        );

        // 视口描述每帧重建：egui 只在字段变化时下发调整命令，
        // 因此换文后的尺寸变化、置顶开关即时生效，且不会与用户拖动冲突。
        let spec = FloatingWindow::new(VIEWPORT_ID, WINDOW_TITLE, layout.size)
            .transparent(true)
            .decorations(false)
            .resizable(false)
            .taskbar(false)
            .always_on_top(cfg.topmost)
            .position(position);

        let mut offset = None;
        floating::show(ctx, &spec, |ctx, ui| {
            offset = self.draw(ctx, ui, cfg, &layout);
        });
        offset
    }

    /// 绘制背景与正文，并处理整窗拖动。
    fn draw(
        &mut self,
        ctx: &Context,
        ui: &mut egui::Ui,
        cfg: &ArticleConfig,
        layout: &TextLayout,
    ) -> Option<(i32, i32)> {
        let rect = ui.max_rect();
        let painter = ui.painter();
        let radius = cfg.radius.clamp(0, 60) as u8;
        // 圆角由原生窗口区域裁剪（见 `core::window::apply_rounded_region`），
        // 背景填满整个矩形，避免 egui 抗锯齿边缘在黑底上留下暗边。
        apply_rounded_region(ctx, WINDOW_TITLE, f32::from(radius));
        painter.rect_filled(
            rect,
            CornerRadius::ZERO,
            widgets::parse_color(&cfg.background),
        );

        // 自定义模式下正文超出可见区域时按内边距裁剪（与旧版 DrawText 行为一致）
        let inner =
            Rect::from_min_max(rect.min + vec2(PAD_X, PAD_Y), rect.max - vec2(PAD_X, PAD_Y));
        if inner.width() > 1.0 && inner.height() > 1.0 {
            let text_color = widgets::parse_color(&cfg.text_color);
            painter.with_clip_rect(inner.intersect(rect)).galley(
                inner.min,
                layout.galley.clone(),
                text_color,
            );
        }

        // 整窗可拖动：内容全部为绘制文本，没有其他可交互控件
        let response = ui.interact(rect, egui::Id::new("article.drag"), Sense::click_and_drag());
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
    fn finish_drag(&self, ctx: &Context, cfg: &ArticleConfig) -> Option<(i32, i32)> {
        let outer = ctx.input(|input| input.viewport().outer_rect)?;
        let ppp = ctx.pixels_per_point().max(0.5);
        let work = work_area_points(ppp);
        Some(reverse_offset(&cfg.anchor, outer, work))
    }
}

/// 正文排版结果（每帧计算一次，保证测量与绘制使用同一份 galley）。
struct TextLayout {
    /// 自动换行后的文本。
    galley: Arc<Galley>,
    /// 窗口尺寸（逻辑像素）。
    size: Vec2,
}

impl TextLayout {
    /// 按尺寸模式测量窗口大小并完成换行排版。
    fn measure(ctx: &Context, cfg: &ArticleConfig, text: &str, work: Rect) -> Self {
        let font = FontId::new(cfg.font_size as f32, family(ctx));
        let color = widgets::parse_color(&cfg.text_color);

        // 完全自适应需要“不换行时的自然宽度”，其余模式直接使用配置宽度
        let natural = if cfg.size_mode == "auto-fit" {
            ctx.fonts(|fonts| {
                fonts
                    .layout_no_wrap(text.to_owned(), font.clone(), color)
                    .size()
                    .x
            })
        } else {
            0.0
        };
        let width = window_width(&cfg.size_mode, cfg, natural, work);
        let wrap = (width - PAD_X * 2.0).max(1.0);
        let galley = ctx.fonts(|fonts| fonts.layout(text.to_owned(), font, color, wrap));
        let height = window_height(&cfg.size_mode, cfg, galley.size().y, work);

        Self {
            galley,
            size: vec2(width, height),
        }
    }
}

/// 窗口宽度：完全自适应取自然宽度，其余取配置宽度；统一限制在工作区 80% 以内。
fn window_width(mode: &str, cfg: &ArticleConfig, natural_width: f32, work: Rect) -> f32 {
    let max_width = (work.width() * MAX_FIT_WIDTH_RATIO).max(MIN_WIDTH);
    match mode {
        "auto-fit" => (natural_width + PAD_X * 2.0).clamp(MIN_WIDTH, max_width),
        _ => (cfg.width.max(MIN_WIDTH as i32) as f32).min(max_width),
    }
}

/// 窗口高度：自定义取配置值，其余随文本高度；统一限制在工作区内。
fn window_height(mode: &str, cfg: &ArticleConfig, text_height: f32, work: Rect) -> f32 {
    let max_height = (work.height() - WORK_AREA_MARGIN).max(MIN_HEIGHT);
    if mode == "custom" {
        (cfg.height.max(MIN_HEIGHT as i32) as f32).min(max_height)
    } else {
        (text_height + PAD_Y * 2.0).clamp(MIN_HEIGHT, max_height)
    }
}

/// 取命名字体族；未绑定时回退默认比例字体，避免 egui 因缺少字体族 panic。
fn family(ctx: &Context) -> FontFamily {
    let family = FontFamily::Name(FAMILY_ARTICLE.into());
    if ctx.fonts(|fonts| fonts.families().contains(&family)) {
        family
    } else {
        FontFamily::Proportional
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

/// 主显示器工作区（逻辑像素 points）。
fn work_area_points(ppp: f32) -> Rect {
    let physical = primary_work_area();
    let min = pos2(physical.left() / ppp, physical.top() / ppp);
    let max = pos2(physical.right() / ppp, physical.bottom() / ppp);
    if max.x > min.x && max.y > min.y {
        Rect::from_min_max(min, max)
    } else {
        Rect::from_min_max(pos2(0.0, 0.0), pos2(1920.0, 1080.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reversed_offset_roundtrips_position() {
        let work = Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 800.0));
        let size = vec2(380.0, 260.0);
        let outer = Rect::from_min_size(pos2(600.0, 250.0), size);

        for anchor in ["top-left", "top-center", "center-right", "bottom-right"] {
            let offset = reverse_offset(anchor, outer, work);
            assert_eq!(
                anchor_pos(anchor, offset, size, work),
                outer.min,
                "锚点 {anchor} 反算后应还原位置"
            );
        }

        // 右中锚点：基准为 (620, 270)，偏移为 (-20, -20)
        assert_eq!(reverse_offset("center-right", outer, work), (-20, -20));
    }

    #[test]
    fn window_size_follows_mode() {
        let work = Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 800.0));

        // 固定宽自适应高：宽度取配置值，高度随文本
        let cfg = ArticleConfig::default();
        assert_eq!(window_width("auto-height", &cfg, 0.0, work), 380.0);
        assert_eq!(window_height("auto-height", &cfg, 300.0, work), 340.0);

        // 完全自适应：宽度随自然宽度，并限制在工作区 80%
        assert_eq!(window_width("auto-fit", &cfg, 156.0, work), 200.0);
        assert_eq!(window_width("auto-fit", &cfg, 2000.0, work), 800.0);

        // 自定义：宽高取配置值，并限制在工作区内
        let cfg = ArticleConfig {
            size_mode: "custom".to_string(),
            width: 700,
            height: 500,
            ..ArticleConfig::default()
        };
        assert_eq!(window_width("custom", &cfg, 0.0, work), 700.0);
        assert_eq!(window_height("custom", &cfg, 100.0, work), 500.0);

        let small = Rect::from_min_size(pos2(0.0, 0.0), vec2(600.0, 300.0));
        assert_eq!(window_width("custom", &cfg, 0.0, small), 480.0);
        assert_eq!(window_height("custom", &cfg, 100.0, small), 284.0);
    }
}
