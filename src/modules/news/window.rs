//! 新闻桌面小窗：自绘深色圆角面板、固定尺寸、内容超出时自动滚动。
//!
//! 视口 `news.mini`：非透明深色面板、无边框、不占任务栏、不可调整大小，
//! 始终置顶由配置 `topmost` 控制；位置按“锚点 + 偏移”摆放并夹回主屏工作区。
//!
//! 布局（全部自绘 + galley，便于精确测量内容高度与裁剪）：
//! - 顶部行：日期 + 星期（文字色）与农历（弱化色），右侧一个“换一天”图标按钮；
//! - 分隔线；
//! - 内容区：编号新闻列表（`01` `02` …，正文按可用宽度换行）与可选的每日提示，
//!   内容总高度超过可视高度时只绘制可视区域（裁剪），并按 `scroll_sec` 秒自动下滚；
//! - 底部状态行：随机回顾倒计时（加载中/失败给出提示），溢出时右侧显示“滚动 x/y”；
//! - 整窗可拖动（按钮区域除外），拖动结束把窗口实际位置反算为“锚点 + 偏移”返回给模块。

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{
    Color32, Context, CornerRadius, FontId, Galley, Painter, Pos2, Rect, Sense, Stroke, StrokeKind,
    TextFormat, Ui, Vec2, ViewportCommand, pos2, text::LayoutJob, vec2,
};

use crate::core::theme;
use crate::core::window::{
    anchor_pos, apply_rounded_region, clamp_to_work_area, primary_work_area,
};
use crate::ui::floating::{self, FloatingWindow};
use crate::ui::icons::{self, Icon};
use crate::ui::widgets;

use super::api::NewsData;
use super::config::{FONT_SIZE_RANGE, HEIGHT_RANGE, NewsConfig, SCROLL_SEC_RANGE, WIDTH_RANGE};

/// 视口唯一标识。
const VIEWPORT_ID: &str = "news.mini";
/// 窗口标题（不在任务栏显示，仅作标识）。
const WINDOW_TITLE: &str = "网络小新闻";
/// 面板圆角。
const PANEL_RADIUS: u8 = 12;
/// 面板水平内边距。
const PADDING_X: f32 = 14.0;
/// 面板垂直内边距。
const PADDING_Y: f32 = 12.0;
/// 顶部行与分隔线之间的间距。
const HEADER_GAP: f32 = 6.0;
/// 内容区与底部状态行之间的间距。
const STATUS_GAP: f32 = 6.0;
/// 顶部“换一天”按钮边长。
const BUTTON_SIZE: f32 = 22.0;
/// 顶部行文本与按钮之间保留的间距。
const BUTTON_GAP: f32 = 6.0;
/// 新闻序号与正文之间的间距。
const NUMBER_GAP: f32 = 5.0;
/// 底部状态行为右侧滚动提示预留的宽度（“滚动 99/99”）。
const SCROLL_INFO_WIDTH: f32 = 64.0;
/// 每次滚动步进占可视高度的比例（保留少量上下文重叠）。
const SCROLL_STEP_RATIO: f32 = 0.85;
/// 判断内容是否溢出时允许的误差（逻辑像素）。
const OVERFLOW_TOLERANCE: f32 = 0.5;
/// 可视高度小于该值时视为无法显示内容，不滚动。
const MIN_VIEW_HEIGHT: f32 = 1.0;
/// 滚动动画时长（秒）。
const SCROLL_ANIM_SECS: f32 = 0.35;
/// 滚动回绕到顶部后的额外停顿（毫秒）。
const SCROLL_PAUSE_MS: u64 = 800;
/// 滚动动画期间的帧间隔（毫秒）。
const ANIM_FRAME_MS: u64 = 16;
/// 错误提示颜色（与主题的错误色一致）。
const ERROR_COLOR: Color32 = Color32::from_rgb(0xE8, 0x5C, 0x5C);

/// 小窗展示所需状态（由模块每帧构造）。
pub struct MiniView<'a> {
    /// 是否正在获取新闻。
    pub loading: bool,
    /// 当前展示的数据（来自网络或离线缓存）。
    pub data: Option<&'a NewsData>,
    /// 错误提示（失败时保留当前内容，只用一行文字说明）。
    pub error: Option<&'a str>,
    /// 距下次随机切换的秒数。
    pub next_rotate_in: i32,
}

/// 用户在窗口中的操作。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WindowAction {
    /// 无操作。
    #[default]
    None,
    /// 点击“换一天”：立即触发下一次随机回顾。
    Refresh,
}

/// 一帧绘制结果：拖动结束的新偏移与用户操作。
#[derive(Default)]
pub struct FrameResult {
    /// 拖动结束后的新偏移 `(offset_x, offset_y)`；未拖动结束时为 `None`。
    pub offset: Option<(i32, i32)>,
    /// 用户操作。
    pub action: WindowAction,
}

/// 底部状态文本的类型（决定颜色）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StatusKind {
    /// 普通提示。
    Info,
    /// 错误提示。
    Error,
}

/// 面板配色：由配置的背景色/文字色派生。
struct Palette {
    /// 背景填充。
    background: Color32,
    /// 细描边（由背景色提亮）。
    border: Color32,
    /// 主要文字色。
    text: Color32,
    /// 弱化文字色。
    text_weak: Color32,
    /// 悬停背景（文字色低透明度叠加）。
    hover: Color32,
    /// 强调色（序号）。
    accent: Color32,
    /// 错误提示色。
    error: Color32,
}

impl Palette {
    /// 由配置派生配色。
    fn from_config(cfg: &NewsConfig) -> Self {
        let background = widgets::parse_color(&cfg.background);
        let text = widgets::parse_color(&cfg.text_color);
        Self {
            background,
            border: border_color(background),
            text,
            text_weak: text.gamma_multiply(0.62),
            hover: Color32::from_rgba_unmultiplied(text.r(), text.g(), text.b(), 26),
            accent: theme::ACCENT,
            error: ERROR_COLOR,
        }
    }
}

/// 描边色：向白色靠拢 12%，深色背景略亮、浅色背景略灰，都能看到细边。
fn border_color(background: Color32) -> Color32 {
    fn lift(channel: u8) -> u8 {
        (channel as f32 + (255.0 - channel as f32) * 0.12).round() as u8
    }
    Color32::from_rgb(
        lift(background.r()),
        lift(background.g()),
        lift(background.b()),
    )
}

/// 内容区的一个排版块。
enum BlockKind {
    /// 一条新闻：两位序号 + 换行后的正文。
    Item {
        number: Arc<Galley>,
        text: Arc<Galley>,
    },
    /// 纯文本块（每日提示 / 无数据占位）。
    Text(Arc<Galley>),
}

/// 内容区排版块及其相对内容区顶部的位置。
struct Block {
    /// 块内容。
    kind: BlockKind,
    /// 相对内容区顶部的位置。
    top: f32,
    /// 块高度。
    height: f32,
}

/// 一帧的完整排版结果（保证测量与绘制使用同一份 galley）。
struct ContentLayout {
    /// 顶部日期行。
    header: Arc<Galley>,
    /// 顶部行高度（不小于按钮边长）。
    header_height: f32,
    /// 顶部行首行高度（用于对齐按钮）。
    header_row_height: f32,
    /// 内容块。
    blocks: Vec<Block>,
    /// 序号列宽。
    number_width: f32,
    /// 内容总高度。
    total_height: f32,
    /// 底部状态文本。
    status: Arc<Galley>,
    /// 底部状态行高度。
    status_height: f32,
    /// 底部状态行首行高度（用于对齐滚动提示）。
    status_row_height: f32,
    /// 底部状态行字号。
    status_font_size: f32,
    /// 底部状态类型。
    status_kind: StatusKind,
}

impl ContentLayout {
    /// 按配置与当前数据完成整窗排版。
    fn build(
        ctx: &Context,
        cfg: &NewsConfig,
        view: &MiniView<'_>,
        content_width: f32,
        palette: &Palette,
    ) -> Self {
        let font_size = cfg.font_size.clamp(FONT_SIZE_RANGE.0, FONT_SIZE_RANGE.1) as f32;

        // 顶部行：日期 + 星期用文字色，农历用弱化色；无数据时显示占位文本
        let header_wrap = (content_width - BUTTON_SIZE - BUTTON_GAP).max(1.0);
        let header_font = FontId::proportional(font_size + 1.0);
        let header = layout_header(ctx, view.data, &header_font, header_wrap, palette);
        let header_height = header.size().y.max(BUTTON_SIZE);
        let header_row_height = header
            .rows
            .first()
            .map(|row| row.size.y)
            .unwrap_or(header_height);

        let body_font = FontId::proportional(font_size);
        let number_font = FontId::proportional((font_size - 1.0).max(8.0));
        let weak_font = FontId::proportional((font_size - 1.0).max(8.0));
        let item_gap = (font_size * 0.5).max(4.0);

        // 序号列宽按两位数字测量
        let number_width = ctx.fonts(|fonts| {
            fonts
                .layout_no_wrap("00".to_string(), number_font.clone(), palette.accent)
                .size()
                .x
        });
        let text_wrap = (content_width - number_width - NUMBER_GAP).max(1.0);

        let mut blocks = Vec::new();
        let mut y = 0.0_f32;
        match view.data {
            Some(data) if !data.news.is_empty() => {
                for (index, item) in data.news.iter().enumerate() {
                    let number = ctx.fonts(|fonts| {
                        fonts.layout_no_wrap(
                            format!("{:02}", index + 1),
                            number_font.clone(),
                            palette.accent,
                        )
                    });
                    let text = ctx.fonts(|fonts| {
                        fonts.layout(item.clone(), body_font.clone(), palette.text, text_wrap)
                    });
                    let height = text.size().y.max(number.size().y);
                    blocks.push(Block {
                        kind: BlockKind::Item { number, text },
                        top: y,
                        height,
                    });
                    y += height + item_gap;
                }
            }
            _ => {
                let text = ctx.fonts(|fonts| {
                    fonts.layout(
                        "暂无新闻内容，正在获取…".to_string(),
                        body_font.clone(),
                        palette.text_weak,
                        content_width,
                    )
                });
                let height = text.size().y;
                blocks.push(Block {
                    kind: BlockKind::Text(text),
                    top: y,
                    height,
                });
                y += height + item_gap;
            }
        }

        // 每日提示放在列表末尾，随内容一起滚动
        if let Some(tip) = view
            .data
            .map(|data| data.tip.trim())
            .filter(|tip| !tip.is_empty())
        {
            let galley = ctx.fonts(|fonts| {
                fonts.layout(
                    format!("每日提示：{tip}"),
                    weak_font,
                    palette.text_weak,
                    content_width,
                )
            });
            let height = galley.size().y;
            y += 2.0;
            blocks.push(Block {
                kind: BlockKind::Text(galley),
                top: y,
                height,
            });
        }
        let total_height = blocks
            .last()
            .map(|block| block.top + block.height)
            .unwrap_or(0.0);

        // 底部状态行：为右侧滚动提示预留固定宽度，避免提示出现时挤动状态文本
        let (line, status_kind) = status_text(view);
        let status_font_size = (font_size - 2.0).max(9.0);
        let status_color = match status_kind {
            StatusKind::Error => palette.error,
            StatusKind::Info => palette.text_weak,
        };
        let status_wrap = (content_width - SCROLL_INFO_WIDTH - BUTTON_GAP).max(1.0);
        let status = ctx.fonts(|fonts| {
            fonts.layout(
                line,
                FontId::proportional(status_font_size),
                status_color,
                status_wrap,
            )
        });
        let status_height = status.size().y;
        let status_row_height = status
            .rows
            .first()
            .map(|row| row.size.y)
            .unwrap_or(status_height);

        Self {
            header,
            header_height,
            header_row_height,
            blocks,
            number_width,
            total_height,
            status,
            status_height,
            status_row_height,
            status_font_size,
            status_kind,
        }
    }
}

/// 顶部日期行：日期 + 星期（文字色）与农历（弱化色），空字段跳过。
fn layout_header(
    ctx: &Context,
    data: Option<&NewsData>,
    font: &FontId,
    wrap_width: f32,
    palette: &Palette,
) -> Arc<Galley> {
    let placeholder = |ctx: &Context| {
        ctx.fonts(|fonts| {
            fonts.layout(
                "正在准备新闻…".to_string(),
                font.clone(),
                palette.text_weak,
                wrap_width,
            )
        })
    };
    let Some(data) = data else {
        return placeholder(ctx);
    };
    let primary = [data.date.trim(), data.day_of_week.trim()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("  ");
    let lunar = data.lunar_date.trim();
    if primary.is_empty() && lunar.is_empty() {
        return placeholder(ctx);
    }

    let mut job = LayoutJob::default();
    job.wrap.max_width = wrap_width;
    let format = |color: Color32| TextFormat {
        font_id: font.clone(),
        color,
        ..Default::default()
    };
    if !primary.is_empty() {
        job.append(&primary, 0.0, format(palette.text));
    }
    if !lunar.is_empty() {
        let separator = if primary.is_empty() { "" } else { "  " };
        job.append(
            &format!("{separator}{lunar}"),
            0.0,
            format(palette.text_weak),
        );
    }
    ctx.fonts(|fonts| fonts.layout_job(job))
}

/// 底部状态文本与类型：加载中 / 失败保留当前内容 / 正常倒计时。
fn status_text(view: &MiniView<'_>) -> (String, StatusKind) {
    let seconds = view.next_rotate_in.max(0);
    if view.loading {
        return (
            format!("随机回顾 · 正在获取（{seconds} 秒后切换）"),
            StatusKind::Info,
        );
    }
    if view.error.is_some() {
        return (
            format!("获取失败，保留当前内容 · {seconds} 秒后切换"),
            StatusKind::Error,
        );
    }
    (format!("随机回顾 · {seconds} 秒后切换"), StatusKind::Info)
}

/// 滚动进度文本：`滚动 当前/总数`（均从 1 开始）。
fn scroll_label(step: usize, steps: usize) -> String {
    format!("滚动 {}/{}", step + 1, steps + 1)
}

/// 内容溢出时的最大滚动步数；不溢出（或可视高度过小）时为 0。
pub fn scroll_steps(total_h: f32, view_h: f32) -> usize {
    if view_h <= MIN_VIEW_HEIGHT || total_h <= view_h + OVERFLOW_TOLERANCE {
        return 0;
    }
    let remaining = total_h - view_h;
    (remaining / scroll_step(view_h)).ceil() as usize
}

/// 指定步数对应的滚动偏移：不溢出时恒为 0，溢出时限制在 `0..=total_h - view_h`。
pub fn scroll_offset(total_h: f32, view_h: f32, step: usize) -> f32 {
    if scroll_steps(total_h, view_h) == 0 {
        return 0.0;
    }
    let max_offset = total_h - view_h;
    (step as f32 * scroll_step(view_h)).clamp(0.0, max_offset)
}

/// 下一步序号：溢出时逐步前进，到达底部后的下一次回绕到 0；不溢出恒为 0。
pub fn next_scroll_step(total_h: f32, view_h: f32, step: usize) -> usize {
    let steps = scroll_steps(total_h, view_h);
    if steps == 0 || step >= steps {
        0
    } else {
        step + 1
    }
}

/// 单次滚动步长：可视高度的 85%，至少 1 像素。
fn scroll_step(view_h: f32) -> f32 {
    (view_h * SCROLL_STEP_RATIO).max(1.0)
}

/// 一次滚动动画（ease-out 从 `from` 到 `to`）。
struct ScrollAnim {
    /// 动画开始时刻。
    start: Instant,
    /// 起始偏移。
    from: f32,
    /// 目标偏移。
    to: f32,
}

/// 新闻桌面小窗。
#[derive(Default)]
pub struct NewsMiniWindow {
    /// 是否已向系统发送开始拖动命令。
    dragging: bool,
    /// 已应用的位置键（锚点, 偏移 X, 偏移 Y, 宽, 高）：只在变化时重新定位，避免覆盖拖动。
    applied: Option<(String, i32, i32, i32, i32)>,
    /// 当前滚动步序号（0 为顶部）。
    scroll_step: usize,
    /// 下一次滚动的时刻；`None` 表示尚未排期。
    scroll_due: Option<Instant>,
    /// 上次生效的滚动间隔（秒）：配置变化时重置滚动。
    scroll_sec: i32,
    /// 当前滚动动画。
    scroll_anim: Option<ScrollAnim>,
    /// 当前数据的日期键：日期变化时重置滚动与计时。
    data_key: Option<String>,
}

impl NewsMiniWindow {
    /// 复位拖动、定位与滚动状态（模块停止或重新启动时调用）。
    pub fn reset(&mut self) {
        self.dragging = false;
        self.applied = None;
        self.scroll_sec = 0;
        self.data_key = None;
        self.reset_scroll();
    }

    /// 重置滚动进度、计时与动画。
    fn reset_scroll(&mut self) {
        self.scroll_step = 0;
        self.scroll_due = None;
        self.scroll_anim = None;
    }

    /// 绘制小窗；返回拖动结束的新偏移与用户操作。
    pub fn show(&mut self, ctx: &Context, view: &MiniView<'_>, cfg: &NewsConfig) -> FrameResult {
        let size = window_size(cfg);
        let mut spec = FloatingWindow::new(VIEWPORT_ID, WINDOW_TITLE, size)
            .transparent(false)
            .decorations(false)
            .resizable(false)
            .taskbar(false)
            .always_on_top(cfg.topmost);

        // 位置只在配置（锚点/偏移/尺寸）变化时下发：用户拖动小窗后不会被每帧位置覆盖
        let key = (
            cfg.anchor.clone(),
            cfg.offset_x,
            cfg.offset_y,
            cfg.width,
            cfg.height,
        );
        if self.applied.as_ref() != Some(&key) {
            spec = spec.position(window_position(ctx, cfg, size));
            self.applied = Some(key);
        }

        let mut result = FrameResult::default();
        floating::show(ctx, &spec, |ctx, ui| {
            result = self.draw(ctx, ui, view, cfg);
        });
        result
    }

    /// 绘制面板、顶部行、内容区与状态行，并处理拖动与按钮。
    fn draw(
        &mut self,
        ctx: &Context,
        ui: &mut Ui,
        view: &MiniView<'_>,
        cfg: &NewsConfig,
    ) -> FrameResult {
        let rect = ui.max_rect();
        let palette = Palette::from_config(cfg);
        let painter = ui.painter();

        // 面板：整窗填充背景色 + Win32 圆角区域裁剪（不依赖 GPU 透明，避免圆角外黑底）
        apply_rounded_region(ctx, WINDOW_TITLE, f32::from(PANEL_RADIUS));
        painter.rect_filled(rect, CornerRadius::ZERO, palette.background);
        painter.rect_stroke(
            rect,
            CornerRadius::same(PANEL_RADIUS),
            Stroke::new(1.0_f32, palette.border),
            StrokeKind::Inside,
        );

        let content_left = rect.left() + PADDING_X;
        let content_right = (rect.right() - PADDING_X).max(content_left + 1.0);
        let content_width = content_right - content_left;
        let header_top = rect.top() + PADDING_Y;

        let layout = ContentLayout::build(ctx, cfg, view, content_width, &palette);
        let header_bottom = header_top + layout.header_height;
        let separator_y = header_bottom + HEADER_GAP;
        let content_top = separator_y + 1.0 + HEADER_GAP;
        let status_top = (rect.bottom() - PADDING_Y - layout.status_height).max(content_top);
        let view_bottom = (status_top - STATUS_GAP).max(content_top);
        let view_height = (view_bottom - content_top).max(0.0);

        // 滚动状态：数据日期或滚动间隔变化时重置，到达间隔后前进一步
        let now = Instant::now();
        self.sync_scroll(now, view, cfg, layout.total_height, view_height);
        let offset = self.rendered_offset(now, layout.total_height, view_height);
        if self.scroll_anim.is_some() {
            // 动画进行中：按帧请求重绘，动画结束后恢复静态
            ctx.request_repaint_after(Duration::from_millis(ANIM_FRAME_MS));
        }

        // 顶部按钮几何（与顶部行首行垂直居中对齐）
        let button_top = header_top + ((layout.header_row_height - BUTTON_SIZE) * 0.5).max(0.0);
        let button_rect = Rect::from_min_size(
            pos2(content_right - BUTTON_SIZE, button_top),
            Vec2::splat(BUTTON_SIZE),
        );

        // 交互：整窗可拖动，但按钮区域不参与拖动；按钮注册在拖动区域之后（位于最上层）
        let header_drag_rect = Rect::from_min_max(
            rect.min,
            pos2(
                (button_rect.left() - BUTTON_GAP).max(rect.left()),
                header_bottom,
            ),
        );
        let body_drag_rect = Rect::from_min_max(pos2(rect.left(), header_bottom), rect.max);
        let header_drag = ui.interact(
            header_drag_rect,
            egui::Id::new("news.mini.drag.header"),
            Sense::click_and_drag(),
        );
        let body_drag = ui.interact(
            body_drag_rect,
            egui::Id::new("news.mini.drag.body"),
            Sense::click_and_drag(),
        );
        let button = ui
            .interact(
                button_rect,
                egui::Id::new("news.mini.refresh"),
                Sense::click(),
            )
            .on_hover_text("换一天");

        // 顶部行与“换一天”按钮
        painter.galley(
            pos2(content_left, header_top),
            layout.header.clone(),
            palette.text,
        );
        if button.hovered() {
            painter.rect_filled(button_rect, CornerRadius::same(6), palette.hover);
        }
        let icon_color = if button.hovered() {
            palette.text
        } else {
            palette.text_weak
        };
        icons::paint(
            painter,
            button_rect.shrink(4.0),
            Icon::Refresh,
            icon_color,
            1.6,
        );

        // 分隔线
        painter.hline(
            content_left..=content_right,
            separator_y,
            Stroke::new(1.0_f32, palette.border),
        );

        // 内容区：只绘制可视范围（裁剪），按滚动偏移上移
        let view_rect = Rect::from_min_max(
            pos2(content_left, content_top),
            pos2(content_right, view_bottom),
        );
        if view_height > 0.0 && view_rect.is_positive() {
            let clipped = painter.with_clip_rect(view_rect.intersect(rect));
            for block in &layout.blocks {
                let top = content_top + block.top - offset;
                // 跳过完全在可视区域外的块
                if top + block.height < view_rect.top() || top > view_rect.bottom() {
                    continue;
                }
                match &block.kind {
                    BlockKind::Item { number, text } => {
                        let first_row = text
                            .rows
                            .first()
                            .map(|row| row.size.y)
                            .unwrap_or(text.size().y);
                        let number_y = top + ((first_row - number.size().y) * 0.5).max(0.0);
                        clipped.galley(
                            pos2(content_left, number_y),
                            number.clone(),
                            palette.accent,
                        );
                        clipped.galley(
                            pos2(content_left + layout.number_width + NUMBER_GAP, top),
                            text.clone(),
                            palette.text,
                        );
                    }
                    BlockKind::Text(galley) => {
                        clipped.galley(pos2(content_left, top), galley.clone(), palette.text_weak);
                    }
                }
            }
        }

        // 底部状态行与滚动进度（内容溢出时附加“滚动 x/y”）
        let scroll_steps_total = scroll_steps(layout.total_height, view_height);
        let scroll_info = (scroll_steps_total > 0)
            .then(|| (self.scroll_step.min(scroll_steps_total), scroll_steps_total));
        draw_status(
            ctx,
            painter,
            &layout,
            &palette,
            view_rect,
            status_top,
            scroll_info,
        );

        // 拖动：按下即交给系统拖动，松开后把窗口实际位置反算为锚点偏移
        let mut result = FrameResult {
            offset: None,
            action: if button.clicked() {
                WindowAction::Refresh
            } else {
                WindowAction::None
            },
        };
        if header_drag.drag_started() || body_drag.drag_started() {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            self.dragging = true;
        }
        if self.dragging && (drag_finished(ctx, &header_drag) || drag_finished(ctx, &body_drag)) {
            self.dragging = false;
            result.offset = self.finish_drag(ctx, cfg);
        }
        result
    }

    /// 同步滚动状态：数据日期/滚动间隔变化时重置；到达间隔后前进一步（底部回绕到 0）。
    fn sync_scroll(
        &mut self,
        now: Instant,
        view: &MiniView<'_>,
        cfg: &NewsConfig,
        total_h: f32,
        view_h: f32,
    ) {
        // 日报数据（日期）变化：偏移重置 0、计时重置
        let data_key = view.data.map(|data| data.date.clone());
        if self.data_key != data_key {
            self.data_key = data_key;
            self.reset_scroll();
        }
        if self.scroll_sec != cfg.scroll_sec {
            self.scroll_sec = cfg.scroll_sec;
            self.reset_scroll();
        }

        let steps = scroll_steps(total_h, view_h);
        if steps == 0 {
            self.reset_scroll();
            return;
        }
        self.scroll_step = self.scroll_step.min(steps);

        let interval = Duration::from_secs(
            cfg.scroll_sec.clamp(SCROLL_SEC_RANGE.0, SCROLL_SEC_RANGE.1) as u64,
        );
        let due = *self.scroll_due.get_or_insert(now + interval);
        if now < due {
            return;
        }

        // 到达底部后回绕到顶部：多停一会儿，方便从头阅读
        let next = next_scroll_step(total_h, view_h, self.scroll_step);
        let pause = if next == 0 && self.scroll_step != 0 {
            Duration::from_millis(SCROLL_PAUSE_MS)
        } else {
            Duration::ZERO
        };
        self.scroll_due = Some(now + interval + pause);

        let from = self.rendered_offset(now, total_h, view_h);
        self.scroll_step = next;
        self.scroll_anim = Some(ScrollAnim {
            start: now,
            from,
            to: scroll_offset(total_h, view_h, next),
        });
    }

    /// 当前应绘制的滚动偏移：动画期间 ease-out 过渡，结束后返回目标偏移。
    fn rendered_offset(&mut self, now: Instant, total_h: f32, view_h: f32) -> f32 {
        let target = scroll_offset(total_h, view_h, self.scroll_step);
        let Some(anim) = self.scroll_anim.as_ref() else {
            return target;
        };
        let elapsed = now.saturating_duration_since(anim.start).as_secs_f32();
        if elapsed >= SCROLL_ANIM_SECS {
            self.scroll_anim = None;
            return target;
        }
        let t = (elapsed / SCROLL_ANIM_SECS).clamp(0.0, 1.0);
        // ease-out cubic
        let eased = 1.0 - (1.0 - t).powi(3);
        let max_offset = (total_h - view_h).max(0.0);
        let to = anim.to.min(max_offset);
        (anim.from + (to - anim.from) * eased).clamp(0.0, max_offset)
    }

    /// 拖动结束：把窗口实际位置反算为“锚点 + 偏移”，配置不会被拖动破坏。
    fn finish_drag(&self, ctx: &Context, cfg: &NewsConfig) -> Option<(i32, i32)> {
        let outer = ctx.input(|input| input.viewport().outer_rect)?;
        let ppp = ctx.pixels_per_point().max(0.5);
        let work = work_area_points(ppp);
        Some(reverse_offset(&cfg.anchor, outer, work))
    }
}

/// 底部状态行：左侧状态文本，内容溢出时右侧显示“滚动 x/y”。
///
/// `view_rect` 为内容可视区域（左右边界即内容区左右边界），`scroll_info` 为
/// `(当前步序号, 总步数)`，未溢出时为 `None`。
fn draw_status(
    ctx: &Context,
    painter: &Painter,
    layout: &ContentLayout,
    palette: &Palette,
    view_rect: Rect,
    status_top: f32,
    scroll_info: Option<(usize, usize)>,
) {
    let color = match layout.status_kind {
        StatusKind::Error => palette.error,
        StatusKind::Info => palette.text_weak,
    };
    painter.galley(
        pos2(view_rect.left(), status_top),
        layout.status.clone(),
        color,
    );

    let Some((step, steps)) = scroll_info else {
        return;
    };
    let label = scroll_label(step, steps);
    let font = FontId::proportional(layout.status_font_size);
    let galley = ctx.fonts(|fonts| fonts.layout_no_wrap(label, font, palette.text_weak));
    let x = (view_rect.right() - galley.size().x).max(view_rect.left());
    let y = status_top + ((layout.status_row_height - galley.size().y) * 0.5).max(0.0);
    painter.galley(pos2(x, y), galley, palette.text_weak);
}

/// 小窗尺寸（逻辑像素），按配置范围裁剪。
fn window_size(cfg: &NewsConfig) -> Vec2 {
    vec2(
        cfg.width.clamp(WIDTH_RANGE.0, WIDTH_RANGE.1) as f32,
        cfg.height.clamp(HEIGHT_RANGE.0, HEIGHT_RANGE.1) as f32,
    )
}

/// 小窗位置：按锚点 + 偏移摆放，并夹回主屏工作区。
fn window_position(ctx: &Context, cfg: &NewsConfig, size: Vec2) -> Pos2 {
    let ppp = ctx.pixels_per_point().max(0.5);
    let work = work_area_points(ppp);
    clamp_to_work_area(
        anchor_pos(&cfg.anchor, (cfg.offset_x, cfg.offset_y), size, work),
        size,
        work,
    )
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
        Rect::from_min_max(Pos2::ZERO, pos2(1920.0, 1080.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_data() -> NewsData {
        NewsData {
            date: "2026-12-20".to_string(),
            news: vec!["第一条".to_string(), "第二条".to_string()],
            tip: String::new(),
            day_of_week: "星期日".to_string(),
            lunar_date: "丙午年十一月十二".to_string(),
            link: "https://example.com/news".to_string(),
            api_updated: String::new(),
        }
    }

    /// 多条目、长正文的数据，用于制造内容溢出。
    fn long_data() -> NewsData {
        let news = (1..=8)
            .map(|index| {
                format!(
                    "第{index}条：这是一条比较长的新闻正文，用来验证窗口高度不足时的裁剪与自动滚动行为。"
                )
            })
            .collect();
        NewsData {
            date: "2026-12-18".to_string(),
            news,
            tip: "今天也要加油，保持好心情。".to_string(),
            day_of_week: "星期五".to_string(),
            lunar_date: "丙午年十一月初十".to_string(),
            link: String::new(),
            api_updated: String::new(),
        }
    }

    /// 用指定尺寸的屏幕矩形运行一帧窗口绘制。
    fn run_frame(
        window: &mut NewsMiniWindow,
        ctx: &Context,
        view: &MiniView<'_>,
        cfg: &NewsConfig,
    ) -> FrameResult {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                vec2(cfg.width as f32, cfg.height as f32),
            )),
            ..Default::default()
        };
        let mut result = FrameResult::default();
        let _ = ctx.run(input, |ctx| {
            result = window.show(ctx, view, cfg);
        });
        result
    }

    #[test]
    fn header_layout_joins_available_parts() {
        let ctx = Context::default();
        let palette = Palette::from_config(&NewsConfig::default());
        let font = FontId::proportional(13.0);
        // 字体在首次 run 后才可用，与窗口绘制时的调用时机一致
        let _ = ctx.run(Default::default(), |ctx| {
            let data = sample_data();
            let header = layout_header(ctx, Some(&data), &font, 200.0, &palette);
            assert_eq!(header.job.text, "2026-12-20  星期日  丙午年十一月十二");

            let mut data = sample_data();
            data.lunar_date.clear();
            let header = layout_header(ctx, Some(&data), &font, 200.0, &palette);
            assert_eq!(header.job.text, "2026-12-20  星期日");

            // 无数据或日期为空时显示占位提示
            let header = layout_header(ctx, None, &font, 200.0, &palette);
            assert_eq!(header.job.text, "正在准备新闻…");
            let header = layout_header(ctx, Some(&NewsData::default()), &font, 200.0, &palette);
            assert_eq!(header.job.text, "正在准备新闻…");
        });
    }

    #[test]
    fn widget_draws_with_and_without_data() {
        // 无渲染后端时 immediate 视口退化为嵌入式，同样会执行绘制闭包，
        // 因此可以在测试中验证布局与状态分支不会 panic。
        let ctx = Context::default();
        let cfg = NewsConfig::default();
        let mut window = NewsMiniWindow::default();

        let data = sample_data();
        let view = MiniView {
            loading: false,
            data: Some(&data),
            error: None,
            next_rotate_in: 12,
        };
        let result = run_frame(&mut window, &ctx, &view, &cfg);
        assert_eq!(result.action, WindowAction::None, "仅绘制不应产生操作");
        assert!(result.offset.is_none(), "未拖动不应返回偏移");
        assert!(window.applied.is_some(), "首次显示后记录已应用的位置");

        // 无数据 + 加载态 + 错误提示同样不应 panic
        let view = MiniView {
            loading: true,
            data: None,
            error: Some("请求超时"),
            next_rotate_in: 0,
        };
        let result = run_frame(&mut window, &ctx, &view, &cfg);
        assert_eq!(result.action, WindowAction::None);

        window.reset();
        assert!(window.applied.is_none(), "复位后重新按配置定位");
    }

    #[test]
    fn overflowing_content_draws_without_panic() {
        let ctx = Context::default();
        let cfg = NewsConfig {
            width: 200,
            height: 120,
            font_size: 14,
            ..NewsConfig::default()
        };
        let mut window = NewsMiniWindow::default();
        let data = long_data();
        let view = MiniView {
            loading: false,
            data: Some(&data),
            error: None,
            next_rotate_in: 7,
        };
        let _ = run_frame(&mut window, &ctx, &view, &cfg);
        assert_eq!(window.scroll_step, 0, "首帧从顶部开始");
        assert!(window.scroll_due.is_some(), "溢出时排期下一次滚动");
    }

    #[test]
    fn status_prioritizes_loading_then_error_then_idle() {
        let data = sample_data();
        let view = MiniView {
            loading: true,
            data: Some(&data),
            error: Some("请求超时"),
            next_rotate_in: 3,
        };
        assert_eq!(
            status_text(&view),
            (
                "随机回顾 · 正在获取（3 秒后切换）".to_string(),
                StatusKind::Info
            )
        );

        let view = MiniView {
            loading: false,
            ..view
        };
        let (text, kind) = status_text(&view);
        assert_eq!(kind, StatusKind::Error);
        assert_eq!(text, "获取失败，保留当前内容 · 3 秒后切换");

        let view = MiniView {
            loading: false,
            data: Some(&data),
            error: None,
            next_rotate_in: -4,
        };
        assert_eq!(
            status_text(&view),
            ("随机回顾 · 0 秒后切换".to_string(), StatusKind::Info)
        );
    }

    #[test]
    fn scroll_label_formats_progress() {
        assert_eq!(scroll_label(0, 3), "滚动 1/4");
        assert_eq!(scroll_label(3, 3), "滚动 4/4");
    }

    #[test]
    fn scroll_functions_stay_zero_when_content_fits() {
        // 内容不溢出：步数为 0、偏移恒为 0、下一步仍为 0
        assert_eq!(scroll_steps(80.0, 100.0), 0);
        assert_eq!(scroll_steps(100.0, 100.0), 0);
        assert_eq!(scroll_steps(100.4, 100.0), 0, "容差内视为不溢出");
        assert_eq!(scroll_steps(500.0, 0.0), 0, "可视高度为 0 时不滚动");

        for step in [0, 1, 5, 100] {
            assert_eq!(scroll_offset(100.0, 100.0, step), 0.0);
            assert_eq!(scroll_offset(50.0, 100.0, step), 0.0);
            assert_eq!(next_scroll_step(100.0, 100.0, step), 0);
        }
    }

    #[test]
    fn scroll_functions_step_and_wrap_when_overflowing() {
        // total=300, view=100：步长 85，最大偏移 200，共 3 步（偏移 0 / 85 / 170 / 200）
        let (total, view) = (300.0_f32, 100.0_f32);
        assert_eq!(scroll_steps(total, view), 3);

        let offsets: Vec<f32> = (0..=3)
            .map(|step| scroll_offset(total, view, step))
            .collect();
        assert_eq!(offsets[0], 0.0);
        assert!((offsets[1] - 85.0).abs() < 0.001);
        assert!((offsets[2] - 170.0).abs() < 0.001);
        assert!((offsets[3] - 200.0).abs() < 0.001, "最后一步夹到最大偏移");
        assert!(
            offsets.windows(2).all(|pair| pair[0] <= pair[1]),
            "偏移单调不回退"
        );

        // 逐步前进并回绕
        let mut step = 0;
        let mut sequence = vec![step];
        for _ in 0..4 {
            step = next_scroll_step(total, view, step);
            sequence.push(step);
        }
        assert_eq!(sequence, vec![0, 1, 2, 3, 0]);

        // 步数越大偏移不会越界
        assert_eq!(scroll_offset(total, view, 99), 200.0);
    }

    #[test]
    fn scroll_state_advances_on_interval_and_wraps() {
        let ctx = Context::default();
        let cfg = NewsConfig {
            width: 200,
            height: 120,
            font_size: 14,
            scroll_sec: 5,
            ..NewsConfig::default()
        };
        let mut window = NewsMiniWindow::default();
        let data = long_data();
        let view = MiniView {
            loading: false,
            data: Some(&data),
            error: None,
            next_rotate_in: 10,
        };

        let _ = run_frame(&mut window, &ctx, &view, &cfg);
        assert_eq!(window.scroll_step, 0);
        assert!(window.scroll_due.is_some());

        // 未到间隔：保持原步数
        let _ = run_frame(&mut window, &ctx, &view, &cfg);
        assert_eq!(window.scroll_step, 0, "未到间隔不应滚动");

        // 模拟到达间隔：前进一步
        window.scroll_due = Some(Instant::now() - Duration::from_secs(1));
        let _ = run_frame(&mut window, &ctx, &view, &cfg);
        assert_eq!(window.scroll_step, 1, "到达间隔后前进一步");
        assert!(window.scroll_anim.is_some(), "步进伴随平滑动画");
        assert!(window.scroll_due.is_some_and(|due| due > Instant::now()));

        // 持续到间隔：最终回绕到顶部
        let mut wrapped = false;
        for _ in 0..500 {
            window.scroll_due = Some(Instant::now() - Duration::from_secs(1));
            let _ = run_frame(&mut window, &ctx, &view, &cfg);
            if window.scroll_step == 0 {
                wrapped = true;
                break;
            }
        }
        assert!(wrapped, "滚动到底后应回绕到顶部");

        // 日期变化：偏移与计时重置
        window.scroll_due = Some(Instant::now() - Duration::from_secs(1));
        let _ = run_frame(&mut window, &ctx, &view, &cfg);
        assert_ne!(window.scroll_step, 0);

        let mut next_day = long_data();
        next_day.date = "2026-12-17".to_string();
        let view = MiniView {
            loading: false,
            data: Some(&next_day),
            error: None,
            next_rotate_in: 10,
        };
        let _ = run_frame(&mut window, &ctx, &view, &cfg);
        assert_eq!(window.scroll_step, 0, "日期变化后回到顶部");
        assert!(window.scroll_due.is_some_and(|due| due > Instant::now()));

        // 高度足够时不再滚动
        let tall = NewsConfig {
            height: 1200,
            ..cfg
        };
        window.scroll_due = Some(Instant::now() - Duration::from_secs(1));
        let _ = run_frame(&mut window, &ctx, &view, &tall);
        assert_eq!(window.scroll_step, 0);
        assert!(window.scroll_due.is_none(), "不溢出时不排期滚动");
    }

    #[test]
    fn reversed_offset_roundtrips_position() {
        let work = Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 800.0));
        let size = vec2(320.0, 300.0);
        let outer = Rect::from_min_size(pos2(500.0, 300.0), size);

        for anchor in ["top-left", "top-center", "center", "bottom-right"] {
            let offset = reverse_offset(anchor, outer, work);
            assert_eq!(
                anchor_pos(anchor, offset, size, work),
                outer.min,
                "锚点 {anchor} 反算后应还原位置"
            );
        }

        // 右下角锚点：基准为 (680, 500)，偏移为 (-180, -200)
        assert_eq!(reverse_offset("bottom-right", outer, work), (-180, -200));
    }

    #[test]
    fn window_size_clamps_to_config_range() {
        let cfg = NewsConfig {
            width: 10,
            height: 99_999,
            ..NewsConfig::default()
        };
        assert_eq!(
            window_size(&cfg),
            vec2(WIDTH_RANGE.0 as f32, HEIGHT_RANGE.1 as f32)
        );
        assert_eq!(window_size(&NewsConfig::default()), vec2(320.0, 300.0));
    }
}
