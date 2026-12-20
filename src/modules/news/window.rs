//! 新闻窗口：自绘深色圆角面板、自定义标题栏与可滚动新闻列表。
//!
//! 两种视口：
//! - `news.main`：独立窗口（520×620），非透明、无系统边框、显示任务栏按钮，
//!   标题栏提供最小化与关闭，拖动由系统窗口管理器执行（`StartDrag`）；
//! - `news.mini`：左上角小窗（340×420），非透明深色面板、无边框、始终置顶、
//!   不占任务栏；标题栏可拖动，底部显示“随机回顾 · N 秒后切换”。
//!
//! 主窗口布局：标题栏（44px）→ 日期/星期/农历 → 分隔线 → 编号新闻列表（占满剩余）
//! → 每日提示（弱化颜色）→ 底部状态区（状态文本 + 刷新/打开原文按钮）。

use chrono::{DateTime, Local};
use egui::{
    Align, Context, CornerRadius, Label, Layout, Pos2, Rect, RichText, ScrollArea, Sense, Stroke,
    StrokeKind, Ui, UiBuilder, ViewportCommand, pos2, vec2,
};

use crate::core::theme;
use crate::core::window::{anchor_pos, clamp_to_work_area, primary_work_area};
use crate::ui::floating::{self, FloatingWindow};
use crate::ui::icons::{self, Icon};

use super::api::{self, NewsData};
use super::config::NewsConfig;

/// 视口唯一标识。
const VIEWPORT_ID: &str = "news.main";
/// 窗口标题。
const WINDOW_TITLE: &str = "网络小新闻";
/// 初始窗口宽度（逻辑像素）。
const WINDOW_WIDTH: f32 = 520.0;
/// 初始窗口高度（逻辑像素）。
const WINDOW_HEIGHT: f32 = 620.0;
/// 面板圆角。
const PANEL_RADIUS: u8 = 12;
/// 面板内边距。
const PADDING: f32 = 16.0;
/// 标题栏高度。
const HEADER_HEIGHT: f32 = 44.0;
/// 标题栏右侧按钮占用的宽度（该区域不参与拖动）。
const BUTTONS_WIDTH: f32 = 72.0;
/// 底部状态区高度。
const STATUS_HEIGHT: f32 = 34.0;
/// 新闻列表最小高度。
const MIN_LIST_HEIGHT: f32 = 80.0;
/// 标题栏按钮尺寸。
const TITLE_BUTTON_SIZE: [f32; 2] = [28.0, 24.0];
/// 标题栏按钮内图标边长。
const TITLE_ICON_SIZE: f32 = 14.0;

/// 小窗视口唯一标识。
const MINI_VIEWPORT_ID: &str = "news.mini";
/// 小窗宽度（逻辑像素）。
const MINI_WIDTH: f32 = 340.0;
/// 小窗高度（逻辑像素）。
const MINI_HEIGHT: f32 = 420.0;
/// 小窗标题栏高度。
const MINI_HEADER_HEIGHT: f32 = 38.0;
/// 小窗内边距。
const MINI_PADDING: f32 = 14.0;
/// 小窗底部状态区高度。
const MINI_STATUS_HEIGHT: f32 = 24.0;
/// 小窗新闻正文字号。
const MINI_FONT_SIZE: f32 = 12.0;

/// 窗口展示所需状态（由模块每帧构造）。
pub struct NewsView<'a> {
    /// 是否正在获取新闻。
    pub loading: bool,
    /// 当前展示的数据（来自网络或缓存）。
    pub data: Option<&'a NewsData>,
    /// 数据是否来自离线缓存。
    pub from_cache: bool,
    /// 数据获取时刻（本地时间）。
    pub updated: Option<DateTime<Local>>,
    /// 错误提示。
    pub error: Option<&'a str>,
}

/// 用户在窗口中的操作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowAction {
    /// 无操作。
    None,
    /// 点击刷新。
    Refresh,
    /// 关闭窗口（含系统关闭请求）。
    Close,
}

impl WindowAction {
    /// 是否无需处理。
    fn is_none(self) -> bool {
        self == Self::None
    }
}

/// 底部状态文本的类型（决定颜色）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StatusKind {
    /// 普通提示。
    Info,
    /// 错误提示。
    Error,
}

/// 新闻窗口。
#[derive(Default)]
pub struct NewsWindow {
    /// 是否已向系统发送开始拖动命令。
    dragging: bool,
}

impl NewsWindow {
    /// 复位拖动状态（窗口关闭或模块停止时调用）。
    pub fn reset(&mut self) {
        self.dragging = false;
    }

    /// 绘制窗口；返回用户操作。
    pub fn show(&mut self, ctx: &Context, view: &NewsView<'_>) -> WindowAction {
        let spec =
            FloatingWindow::new(VIEWPORT_ID, WINDOW_TITLE, vec2(WINDOW_WIDTH, WINDOW_HEIGHT))
                .transparent(false)
                .decorations(false)
                .resizable(false)
                .taskbar(true);

        let mut action = WindowAction::None;
        floating::show(ctx, &spec, |ctx, ui| {
            // 系统关闭请求（Alt+F4、任务栏关闭）与标题栏关闭一致处理，
            // 只隐藏视口而不退出程序，保证模块可以再次打开窗口。
            if ctx.input(|input| input.viewport().close_requested()) {
                action = WindowAction::Close;
                return;
            }
            action = self.draw(ctx, ui, view);
        });
        action
    }

    /// 绘制面板、标题栏与内容。
    fn draw(&mut self, ctx: &Context, ui: &mut Ui, view: &NewsView<'_>) -> WindowAction {
        let rect = ui.max_rect();
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(PANEL_RADIUS), theme::PANEL);
        painter.rect_stroke(
            rect,
            CornerRadius::same(PANEL_RADIUS),
            Stroke::new(1.0_f32, theme::BORDER),
            StrokeKind::Inside,
        );

        let header = Rect::from_min_size(rect.min, vec2(rect.width(), HEADER_HEIGHT));
        let body = Rect::from_min_max(
            pos2(rect.left() + PADDING, header.bottom()),
            pos2(rect.right() - PADDING, rect.bottom() - PADDING),
        );

        let action = self.header(ctx, ui, header);
        if !action.is_none() {
            return action;
        }
        self.body(ui, body, view)
    }

    /// 标题栏：标题、最小化、关闭，空白处可拖动窗口。
    fn header(&mut self, ctx: &Context, ui: &mut Ui, rect: Rect) -> WindowAction {
        // 按钮区域之外才响应拖动，避免与按钮点击抢事件
        let drag_rect =
            Rect::from_min_max(rect.min, pos2(rect.right() - BUTTONS_WIDTH, rect.bottom()));
        let response = ui.interact(
            drag_rect,
            egui::Id::new("news.header"),
            Sense::click_and_drag(),
        );
        if response.drag_started() {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            self.dragging = true;
        }
        if self.dragging
            && (response.drag_stopped() || ctx.input(|input| input.pointer.any_released()))
        {
            self.dragging = false;
        }

        let mut action = WindowAction::None;
        let inner = Rect::from_min_max(
            pos2(rect.left() + PADDING, rect.top()),
            pos2(rect.right() - PADDING, rect.bottom()),
        );
        ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
            ui.horizontal_centered(|ui| {
                ui.label(
                    RichText::new(WINDOW_TITLE)
                        .strong()
                        .size(15.0)
                        .color(theme::TEXT),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if title_button(ui, Icon::Close, "关闭").clicked() {
                        action = WindowAction::Close;
                    }
                    if title_button(ui, Icon::Minimize, "最小化").clicked() {
                        ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                    }
                });
            });
        });
        action
    }

    /// 内容区：日期信息、新闻列表、每日提示与底部状态区。
    fn body(&self, ui: &mut Ui, rect: Rect, view: &NewsView<'_>) -> WindowAction {
        let mut action = WindowAction::None;
        ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
            ui.vertical(|ui| {
                let meta = view.data.map(meta_line).unwrap_or_default();
                if meta.is_empty() {
                    ui.label(
                        RichText::new("暂无日期信息")
                            .small()
                            .color(theme::TEXT_WEAK),
                    );
                } else {
                    ui.label(RichText::new(meta).size(14.0).color(theme::TEXT));
                }
                ui.add_space(2.0);
                ui.separator();
                ui.add_space(4.0);

                let tip = view
                    .data
                    .map(|data| data.tip.trim())
                    .filter(|tip| !tip.is_empty());
                let tip_height = tip.map(|text| tip_height(ui, text)).unwrap_or(0.0);
                let list_height =
                    (ui.available_height() - tip_height - STATUS_HEIGHT).max(MIN_LIST_HEIGHT);

                ScrollArea::vertical()
                    .max_height(list_height)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        match view.data {
                            Some(data) if !data.news.is_empty() => {
                                for (index, item) in data.news.iter().enumerate() {
                                    news_item(ui, index + 1, item);
                                }
                            }
                            _ => {
                                ui.label(
                                    RichText::new("暂无新闻内容，点击“刷新”重新获取。")
                                        .color(theme::TEXT_WEAK),
                                );
                            }
                        }
                    });

                if let Some(text) = tip {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!("每日提示：{text}"))
                            .small()
                            .color(theme::TEXT_WEAK),
                    );
                }

                ui.add_space(4.0);
                action = self.status(ui, view);
            });
        });
        action
    }

    /// 底部状态区：左侧状态文本，右侧刷新与打开原文按钮。
    fn status(&self, ui: &mut Ui, view: &NewsView<'_>) -> WindowAction {
        let mut action = WindowAction::None;
        let (text, kind) = status_text(view);
        let color = match kind {
            StatusKind::Error => ui.visuals().error_fg_color,
            StatusKind::Info => theme::TEXT_WEAK,
        };

        ui.horizontal(|ui| {
            ui.label(RichText::new(text).small().color(color));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(!view.loading, egui::Button::new("刷新"))
                    .clicked()
                {
                    action = WindowAction::Refresh;
                }
                if let Some(link) = view.data.and_then(|data| api::openable_link(&data.link)) {
                    if ui.button("打开原文").clicked() {
                        open_in_browser(link);
                    }
                }
            });
        });
        action
    }
}

/// 小窗展示所需状态（由模块每帧构造）。
pub struct MiniView<'a> {
    /// 是否正在获取新闻。
    pub loading: bool,
    /// 当前展示的数据。
    pub data: Option<&'a NewsData>,
    /// 错误提示（失败时保留当前内容，只用一行文字说明）。
    pub error: Option<&'a str>,
    /// 距下次随机切换的秒数。
    pub next_rotate_in: i32,
}

/// 左上角新闻小窗。
#[derive(Default)]
pub struct NewsMiniWindow {
    /// 是否已向系统发送开始拖动命令。
    dragging: bool,
    /// 已应用的位置配置（锚点, 偏移 X, 偏移 Y）：只在变化时重新定位。
    applied: Option<(String, i32, i32)>,
}

impl NewsMiniWindow {
    /// 复位拖动与定位状态（窗口关闭或模块停止时调用）。
    pub fn reset(&mut self) {
        self.dragging = false;
        self.applied = None;
    }

    /// 绘制小窗；返回用户操作。
    pub fn show(&mut self, ctx: &Context, view: &MiniView<'_>, cfg: &NewsConfig) -> WindowAction {
        let mut spec = FloatingWindow::new(
            MINI_VIEWPORT_ID,
            WINDOW_TITLE,
            vec2(MINI_WIDTH, MINI_HEIGHT),
        )
        .transparent(false)
        .decorations(false)
        .resizable(false)
        .taskbar(false)
        .always_on_top(true);

        // 位置只在配置变化时下发：用户拖动小窗后不会被每帧位置覆盖
        let key = (
            cfg.mini_anchor.clone(),
            cfg.mini_offset_x,
            cfg.mini_offset_y,
        );
        if self.applied.as_ref() != Some(&key) {
            spec = spec.position(mini_position(ctx, cfg));
            self.applied = Some(key);
        }

        let mut action = WindowAction::None;
        floating::show(ctx, &spec, |ctx, ui| {
            // 系统关闭请求（Alt+F4）与标题栏关闭一致：只隐藏小窗，模块继续运行
            if ctx.input(|input| input.viewport().close_requested()) {
                action = WindowAction::Close;
                return;
            }
            action = self.draw(ctx, ui, view);
        });
        action
    }

    /// 绘制面板、标题栏与内容。
    fn draw(&mut self, ctx: &Context, ui: &mut Ui, view: &MiniView<'_>) -> WindowAction {
        let rect = ui.max_rect();
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(PANEL_RADIUS), theme::PANEL);
        painter.rect_stroke(
            rect,
            CornerRadius::same(PANEL_RADIUS),
            Stroke::new(1.0_f32, theme::BORDER),
            StrokeKind::Inside,
        );

        let header = Rect::from_min_size(rect.min, vec2(rect.width(), MINI_HEADER_HEIGHT));
        let body = Rect::from_min_max(
            pos2(rect.left() + MINI_PADDING, header.bottom()),
            pos2(rect.right() - MINI_PADDING, rect.bottom() - MINI_PADDING),
        );

        let action = self.header(ctx, ui, header);
        if !action.is_none() {
            return action;
        }
        self.body(ui, body, view)
    }

    /// 标题栏：标题、最小化、关闭，空白处可拖动窗口。
    fn header(&mut self, ctx: &Context, ui: &mut Ui, rect: Rect) -> WindowAction {
        let drag_rect =
            Rect::from_min_max(rect.min, pos2(rect.right() - BUTTONS_WIDTH, rect.bottom()));
        let response = ui.interact(
            drag_rect,
            egui::Id::new("news.mini.header"),
            Sense::click_and_drag(),
        );
        if response.drag_started() {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            self.dragging = true;
        }
        if self.dragging
            && (response.drag_stopped() || ctx.input(|input| input.pointer.any_released()))
        {
            self.dragging = false;
        }

        let mut action = WindowAction::None;
        let inner = Rect::from_min_max(
            pos2(rect.left() + MINI_PADDING, rect.top()),
            pos2(rect.right() - MINI_PADDING, rect.bottom()),
        );
        ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
            ui.horizontal_centered(|ui| {
                ui.label(
                    RichText::new(WINDOW_TITLE)
                        .strong()
                        .size(13.0)
                        .color(theme::TEXT),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if title_button(ui, Icon::Close, "关闭").clicked() {
                        action = WindowAction::Close;
                    }
                    if title_button(ui, Icon::Minimize, "最小化").clicked() {
                        ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                    }
                });
            });
        });
        action
    }

    /// 内容区：日期行、紧凑新闻列表与底部“随机回顾 · N 秒后切换”状态。
    fn body(&self, ui: &mut Ui, rect: Rect, view: &MiniView<'_>) -> WindowAction {
        ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
            ui.vertical(|ui| {
                let meta = view.data.map(mini_meta).unwrap_or_default();
                if meta.is_empty() {
                    ui.label(
                        RichText::new("正在准备新闻…")
                            .small()
                            .color(theme::TEXT_WEAK),
                    );
                } else {
                    ui.label(
                        RichText::new(meta)
                            .size(MINI_FONT_SIZE + 1.0)
                            .color(theme::TEXT),
                    );
                }
                ui.add_space(2.0);
                ui.separator();
                ui.add_space(2.0);

                let list_height = (ui.available_height() - MINI_STATUS_HEIGHT).max(MIN_LIST_HEIGHT);
                ScrollArea::vertical()
                    .id_salt("news.mini.list")
                    .max_height(list_height)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        match view.data {
                            Some(data) if !data.news.is_empty() => {
                                for (index, item) in data.news.iter().enumerate() {
                                    mini_item(ui, index + 1, item);
                                }
                            }
                            _ => {
                                ui.label(
                                    RichText::new("暂无新闻内容")
                                        .small()
                                        .color(theme::TEXT_WEAK),
                                );
                            }
                        }
                    });

                ui.add_space(4.0);
                let (text, kind) = mini_status(view);
                let color = match kind {
                    StatusKind::Error => ui.visuals().error_fg_color,
                    StatusKind::Info => theme::TEXT_WEAK,
                };
                ui.label(RichText::new(text).small().color(color));
            });
        });
        WindowAction::None
    }
}

/// 小窗位置：按锚点 + 偏移摆放，并夹回主屏工作区。
fn mini_position(ctx: &Context, cfg: &NewsConfig) -> Pos2 {
    let ppp = ctx.pixels_per_point().max(0.5);
    let work = work_area_points(ppp);
    let size = vec2(MINI_WIDTH, MINI_HEIGHT);
    clamp_to_work_area(
        anchor_pos(
            &cfg.mini_anchor,
            (cfg.mini_offset_x, cfg.mini_offset_y),
            size,
            work,
        ),
        size,
        work,
    )
}

/// 主屏工作区（物理像素 → 逻辑像素）。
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

/// 小窗日期行：日期 + 星期（空间不足时省略农历）。
fn mini_meta(data: &NewsData) -> String {
    [data.date.trim(), data.day_of_week.trim()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("  ")
}

/// 小窗底部状态：随机回顾与倒计时；失败时保留内容并提示。
fn mini_status(view: &MiniView<'_>) -> (String, StatusKind) {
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

/// 小窗单条新闻：两位序号 + 小字号自动换行正文。
fn mini_item(ui: &mut Ui, index: usize, text: &str) {
    ui.horizontal_top(|ui| {
        ui.label(
            RichText::new(format!("{index:02}"))
                .size(MINI_FONT_SIZE - 1.0)
                .color(theme::ACCENT),
        );
        ui.add(Label::new(RichText::new(text).size(MINI_FONT_SIZE).color(theme::TEXT)).wrap());
    });
    ui.add_space(4.0);
}

/// 标题栏小按钮（自绘图标，悬停高亮并显示说明）。
fn title_button(ui: &mut Ui, icon: Icon, tooltip: &str) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(
        vec2(TITLE_BUTTON_SIZE[0], TITLE_BUTTON_SIZE[1]),
        Sense::click(),
    );
    let color = if response.hovered() {
        theme::TEXT
    } else {
        theme::TEXT_WEAK
    };
    if response.hovered() {
        ui.painter()
            .rect_filled(rect.shrink(2.0), CornerRadius::same(6), theme::HOVER);
    }
    let icon_rect = Rect::from_center_size(rect.center(), vec2(TITLE_ICON_SIZE, TITLE_ICON_SIZE));
    icons::paint(ui.painter(), icon_rect, icon, color, 1.6);
    response.on_hover_text(tooltip)
}

/// 单条新闻：序号 + 自动换行正文。
fn news_item(ui: &mut Ui, index: usize, text: &str) {
    ui.horizontal_top(|ui| {
        ui.label(
            RichText::new(format!("{index:02}."))
                .small()
                .color(theme::ACCENT),
        );
        ui.add(Label::new(RichText::new(text).color(theme::TEXT)).wrap());
    });
    ui.add_space(6.0);
}

/// 日期行：日期 + 星期 + 农历（空字段跳过）。
fn meta_line(data: &NewsData) -> String {
    [
        data.date.trim(),
        data.day_of_week.trim(),
        data.lunar_date.trim(),
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join("  ")
}

/// 每日提示占用的高度（含换行与上方间距）。
fn tip_height(ui: &Ui, text: &str) -> f32 {
    let width = (ui.available_width() - 8.0).max(80.0);
    let galley = ui.fonts(|fonts| {
        fonts.layout(
            format!("每日提示：{text}"),
            egui::FontId::proportional(12.0),
            theme::TEXT_WEAK,
            width,
        )
    });
    galley.size().y + 6.0
}

/// 底部状态文本与类型。
fn status_text(view: &NewsView<'_>) -> (String, StatusKind) {
    if view.loading {
        return ("正在获取新闻…".to_string(), StatusKind::Info);
    }

    let cached = view.from_cache.then(|| match view.updated {
        Some(time) => format!("离线缓存（{}）", hm(time)),
        None => "离线缓存".to_string(),
    });

    if let Some(error) = view.error {
        let text = match &cached {
            Some(label) => format!("{error} · {label}"),
            None => error.to_string(),
        };
        return (text, StatusKind::Error);
    }

    match cached {
        Some(label) => (label, StatusKind::Info),
        None => match view.updated {
            Some(time) => (format!("更新于 {}", hm(time)), StatusKind::Info),
            None => ("暂无数据".to_string(), StatusKind::Info),
        },
    }
}

/// 时刻 → `HH:MM`。
fn hm(time: DateTime<Local>) -> String {
    time.format("%H:%M").to_string()
}

/// 用默认浏览器打开原文链接。
///
/// 先经 [`api::openable_link`] 校验，避免把异常内容交给系统；
/// 使用 `rundll32 url.dll,FileProtocolHandler` 而不是 `cmd /C start`，
/// 既不弹出控制台窗口，也不会被链接中的 `&` 等字符影响。
fn open_in_browser(link: &str) {
    let Some(url) = api::openable_link(link) else {
        log::warn!("新闻原文链接不可用，已忽略");
        return;
    };
    match std::process::Command::new("rundll32.exe")
        .arg("url.dll,FileProtocolHandler")
        .arg(url)
        .spawn()
    {
        Ok(_) => log::info!("已在默认浏览器中打开新闻原文"),
        Err(err) => log::warn!("打开新闻原文失败：{err}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_data() -> NewsData {
        NewsData {
            date: "2026-12-20".to_string(),
            news: vec!["第一条".to_string()],
            tip: String::new(),
            day_of_week: "星期日".to_string(),
            lunar_date: "丙午年十一月十二".to_string(),
            link: "https://example.com/news".to_string(),
            api_updated: String::new(),
        }
    }

    /// 固定时刻（本地时间）。
    fn at(hour: u32, minute: u32) -> DateTime<Local> {
        use chrono::TimeZone;
        Local
            .with_ymd_and_hms(2026, 12, 20, hour, minute, 0)
            .single()
            .expect("合法时间")
    }

    #[test]
    fn meta_line_joins_available_parts() {
        let mut data = sample_data();
        assert_eq!(meta_line(&data), "2026-12-20  星期日  丙午年十一月十二");

        data.day_of_week.clear();
        assert_eq!(meta_line(&data), "2026-12-20  丙午年十一月十二");

        let empty = NewsData::default();
        assert_eq!(meta_line(&empty), "");
    }

    #[test]
    fn draws_window_with_and_without_data() {
        // 无渲染后端时 immediate 视口退化为嵌入式，同样会执行绘制闭包，
        // 因此可以在测试中验证布局与状态分支不会 panic。
        let ctx = Context::default();
        let data = sample_data();

        let mut window = NewsWindow::default();
        let view = NewsView {
            loading: false,
            data: Some(&data),
            from_cache: true,
            updated: Some(at(8, 30)),
            error: Some("请求超时"),
        };
        let mut action = WindowAction::Refresh;
        let _ = ctx.run(Default::default(), |ctx| {
            action = window.show(ctx, &view);
        });
        assert_eq!(action, WindowAction::None, "仅绘制不应产生操作");

        let view = NewsView {
            loading: true,
            data: None,
            from_cache: false,
            updated: None,
            error: None,
        };
        let _ = ctx.run(Default::default(), |ctx| {
            action = window.show(ctx, &view);
        });
        assert_eq!(action, WindowAction::None);
    }

    #[test]
    fn status_prioritizes_loading_then_error_then_cache() {
        let data = sample_data();
        let view = NewsView {
            loading: true,
            data: Some(&data),
            from_cache: true,
            updated: Some(at(8, 30)),
            error: Some("请求超时"),
        };
        assert_eq!(status_text(&view).0, "正在获取新闻…");

        let view = NewsView {
            loading: false,
            ..view
        };
        let (text, kind) = status_text(&view);
        assert_eq!(kind, StatusKind::Error);
        assert!(text.contains("请求超时"), "{text}");
        assert!(text.contains("离线缓存（08:30）"), "{text}");
    }

    #[test]
    fn status_shows_update_time_or_cache_only() {
        let data = sample_data();
        let view = NewsView {
            loading: false,
            data: Some(&data),
            from_cache: false,
            updated: Some(at(9, 5)),
            error: None,
        };
        assert_eq!(
            status_text(&view),
            ("更新于 09:05".to_string(), StatusKind::Info)
        );

        let view = NewsView {
            from_cache: true,
            updated: None,
            ..view
        };
        assert_eq!(status_text(&view).0, "离线缓存");

        let view = NewsView {
            data: None,
            from_cache: false,
            updated: None,
            ..view
        };
        assert_eq!(
            status_text(&view),
            ("暂无数据".to_string(), StatusKind::Info)
        );
    }

    #[test]
    fn window_action_helper_matches() {
        assert!(WindowAction::None.is_none());
        assert!(!WindowAction::Refresh.is_none());
        assert!(!WindowAction::Close.is_none());
    }

    #[test]
    fn mini_window_draws_with_and_without_data() {
        let ctx = Context::default();
        let data = sample_data();
        let mut window = NewsMiniWindow::default();
        let cfg = NewsConfig::default();

        let view = MiniView {
            loading: false,
            data: Some(&data),
            error: None,
            next_rotate_in: 12,
        };
        let mut action = WindowAction::Refresh;
        let _ = ctx.run(Default::default(), |ctx| {
            action = window.show(ctx, &view, &cfg);
        });
        assert_eq!(action, WindowAction::None, "仅绘制不应产生操作");
        assert!(window.applied.is_some(), "首次显示后记录已应用的位置");

        // 无数据 + 加载态 + 错误提示同样不应 panic
        let view = MiniView {
            loading: true,
            data: None,
            error: Some("请求超时"),
            next_rotate_in: 0,
        };
        let _ = ctx.run(Default::default(), |ctx| {
            action = window.show(ctx, &view, &cfg);
        });
        assert_eq!(action, WindowAction::None);

        window.reset();
        assert!(window.applied.is_none(), "复位后重新按配置定位");
    }

    #[test]
    fn mini_meta_uses_date_and_weekday() {
        let data = sample_data();
        assert_eq!(mini_meta(&data), "2026-12-20  星期日");
        assert_eq!(mini_meta(&NewsData::default()), "");
    }

    #[test]
    fn mini_status_shows_rotation_countdown() {
        let data = sample_data();
        let view = MiniView {
            loading: false,
            data: Some(&data),
            error: None,
            next_rotate_in: 9,
        };
        assert_eq!(
            mini_status(&view),
            ("随机回顾 · 9 秒后切换".to_string(), StatusKind::Info)
        );

        let loading = MiniView {
            loading: true,
            data: Some(&data),
            error: None,
            next_rotate_in: 3,
        };
        assert!(mini_status(&loading).0.contains("正在获取"));

        let failed = MiniView {
            loading: false,
            data: Some(&data),
            error: Some("请求超时"),
            next_rotate_in: -4,
        };
        assert_eq!(
            mini_status(&failed),
            (
                "获取失败，保留当前内容 · 0 秒后切换".to_string(),
                StatusKind::Error
            )
        );
    }
}
