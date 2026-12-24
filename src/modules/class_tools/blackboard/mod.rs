//! 黑板工具：全屏画板（选择 / 笔迹 / 橡皮 / 漫游）+ 多页 + 触屏掌拒。
//!
//! 窗口覆盖当前显示器（尺寸取显示器逻辑尺寸并在右下各留 1 像素，位置 `0,0`；
//! 原因见 [`viewport_size`]），无边框、始终置顶、不占任务栏；
//! 背景整屏填充配置色，底部工具条与右下角翻页控件均为自绘按钮。
//!
//! 交互约定：
//! - 笔迹模式拖动书写；再次点击已激活的「笔迹」按钮打开颜色/粗细浮层；
//! - 橡皮模式拖动擦除，几何擦除算法见 [`canvas`]；
//! - 选择模式拖框选中，在选框内拖动整体移动，点击空白清除选择；
//! - 漫游模式拖动平移当前页视图，切页保留各自平移量；
//! - 笔迹模式下启用掌拒后，接触面积超过阈值的触点自动作为橡皮（见 [`palm`]）。
//!
//! 笔记生命周期：画板内容属于 [`BlackboardTool`] 的会话状态，**关闭窗口、模块停用
//! 都不会清空**，再次打开会恢复上次内容与当前页（模式回到笔迹并清除选择/浮层/拖拽）；
//! 只有退出程序才会丢失。需要长期保存时用右上角的「导出笔记」（JSON，见 [`storage`]），
//! 或通过「导入笔记」替换当前内容（已有笔迹时先要求确认）。系统文件对话框打开期间
//! 黑板窗口会临时隐藏，对话框关闭后恢复置顶，避免全屏置顶窗口把对话框压在后面。
//!
//! 对外接口（`new` / `is_open` / `open` / `close` / `ui` / `settings_ui`）保持不变：
//! [`BlackboardTool::ui`] 每帧绘制窗口并返回配置是否变化，由班级工具模块统一保存。

mod canvas;
mod palm;
mod storage;

use std::path::{Path, PathBuf};

use egui::{
    Align2, Color32, Context, CornerRadius, FontId, Id, Pos2, Rect, RichText, Sense, Stroke,
    StrokeKind, Ui, UiBuilder, Vec2, pos2, vec2,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetWindowThreadProcessId, HWND_TOPMOST, SW_HIDE, SW_SHOWNOACTIVATE,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos, ShowWindow,
};
use windows::core::{HSTRING, PCWSTR};

use crate::core::paths::Paths;
use crate::core::theme;
use crate::ui::floating::{self, FloatingWindow};
use crate::ui::icons::{self, Icon};
use crate::ui::widgets;

use super::config::{
    BlackboardConfig, ERASER_WIDTH_RANGE, PALM_AREA_RANGE, PALM_MODES, PEN_WIDTH_RANGE,
};
use canvas::{Board, Stroke as InkStroke};
use palm::PalmPhase;

/// 视口唯一标识。
const VIEWPORT_ID: &str = "class_tools.blackboard";
/// 窗口标题（同时用于掌拒定位窗口）。
const WINDOW_TITLE: &str = "黑板";
/// 无法读取显示器尺寸时的兜底分辨率（逻辑像素）。
const FALLBACK_MONITOR: [f32; 2] = [1280.0, 720.0];
/// “退出黑板”按钮尺寸。
const EXIT_BUTTON_SIZE: [f32; 2] = [120.0, 32.0];
/// 底部工具条高度（含上下留白）。
const FOOTER_HEIGHT: f32 = 88.0;
/// 底部控件距屏幕边缘的留白。
const FOOTER_MARGIN: f32 = 20.0;
/// 工具按钮尺寸。
const TOOL_BUTTON_SIZE: [f32; 2] = [64.0, 52.0];
/// 工具按钮间距。
const TOOL_BUTTON_GAP: f32 = 8.0;
/// 翻页按钮尺寸。
const PAGE_BUTTON_SIZE: [f32; 2] = [72.0, 32.0];
/// “新建页”按钮尺寸。
const NEW_PAGE_BUTTON_SIZE: [f32; 2] = [82.0, 32.0];
/// 页码文本宽度。
const PAGE_LABEL_WIDTH: f32 = 64.0;
/// 翻页控件间距。
const PAGE_GAP: f32 = 6.0;
/// 笔迹配置浮层尺寸（含顶部示例笔迹预览区）。
const PEN_POPUP_SIZE: [f32; 2] = [268.0, 194.0];
/// 笔迹配置浮层内示例笔迹预览区高度。
const PEN_PREVIEW_HEIGHT: f32 = 28.0;
/// 橡皮配置浮层尺寸（粗细滑块 + “清空当前页”按钮 + 状态行）。
const ERASER_POPUP_SIZE: [f32; 2] = [268.0, 148.0];
/// 浮层内按钮高度。
const POPUP_BUTTON_HEIGHT: f32 = 30.0;
/// 浮层与工具条的垂直间距。
const POPUP_GAP: f32 = 10.0;
/// 浮层内边距。
const POPUP_PADDING: f32 = 14.0;
/// 预设色块直径。
const SWATCH_SIZE: f32 = 26.0;
/// 笔迹采样最小间距（逻辑像素），过滤重复点。
const MIN_POINT_DISTANCE: f32 = 0.8;
/// 选择框最小边长，小于该值视为点击而非框选。
const MIN_SELECT_SIZE: f32 = 3.0;
/// 工具条底色。
const BAR_FILL: Color32 = Color32::from_black_alpha(110);
/// 工具条悬停底色。
const BAR_HOVER: Color32 = Color32::from_black_alpha(175);
/// 工具条文字色（白色 215 不透明度，预乘形式以保证 const）。
const BAR_TEXT: Color32 = Color32::from_rgba_premultiplied(215, 215, 215, 215);
/// 禁用控件文字色（白色 70 不透明度）。
const BAR_TEXT_DISABLED: Color32 = Color32::from_rgba_premultiplied(70, 70, 70, 70);
/// 工具按钮内的图标边长。
const ICON_SIZE: f32 = 22.0;
/// 图标 + 文字按钮内的图标边长。
const TEXT_BUTTON_ICON_SIZE: f32 = 14.0;
/// 图标 + 文字按钮内的图文间距。
const ICON_TEXT_GAP: f32 = 5.0;
/// 预设笔迹颜色。
const PRESET_COLORS: [Color32; 6] = [
    Color32::WHITE,
    Color32::from_rgb(0xFF, 0xE0, 0x6B),
    Color32::from_rgb(0xFF, 0xA5, 0x4A),
    Color32::from_rgb(0xFF, 0x6B, 0x6B),
    Color32::from_rgb(0x6B, 0xE3, 0xD6),
    Color32::from_rgb(0x7F, 0xB6, 0xFF),
];
/// 右上角笔记按钮（导出 / 导入）尺寸。
const ACTION_BUTTON_SIZE: [f32; 2] = [104.0, 32.0];
/// 笔记按钮间距。
const ACTION_GAP: f32 = 8.0;
/// 笔记操作提示与按钮的垂直间距。
const NOTICE_GAP: f32 = 8.0;
/// 导入确认面板尺寸。
const CONFIRM_PANEL_SIZE: [f32; 2] = [380.0, 108.0];
/// 导入确认面板内按钮尺寸。
const CONFIRM_BUTTON_SIZE: [f32; 2] = [116.0, 30.0];
/// 导入确认面板内按钮间距。
const CONFIRM_BUTTON_GAP: f32 = 12.0;
/// 错误提示文字色（与工具条文字同为预乘形式以保证 const）。
const NOTICE_ERROR: Color32 = Color32::from_rgba_premultiplied(255, 154, 154, 255);

/// 黑板工具。
pub struct BlackboardTool {
    /// 窗口是否打开。
    open: bool,
    /// 画板内容（会话级：关闭窗口与模块停用都保留，仅退出程序时释放）。
    board: Board,
    /// 当前工具模式。
    mode: Mode,
    /// 进行中的拖动。
    drag: Option<Drag>,
    /// 笔迹配置浮层是否展开。
    pen_popup: bool,
    /// 橡皮配置浮层是否展开。
    eraser_popup: bool,
    /// 橡皮浮层内是否显示“已清空当前页”提示。
    clear_notice: bool,
    /// 最近一次导入 / 导出操作的结果提示。
    notice: Option<Notice>,
    /// 等待确认覆盖当前笔记的导入文件。
    pending_import: Option<PathBuf>,
    /// 掌拒状态（窗口就绪后挂接）。
    palm: palm::PalmGuard,
    /// 上一次手掌触点（画板坐标），用于跨帧连接橡皮轨迹。
    palm_last: Option<Pos2>,
    /// 是否已请求关闭（由工具条或系统触发）。
    close_pending: bool,
}

impl Default for BlackboardTool {
    fn default() -> Self {
        Self::new()
    }
}

impl BlackboardTool {
    /// 创建未打开的黑板。
    pub fn new() -> Self {
        Self {
            open: false,
            board: Board::new(),
            mode: Mode::Pen,
            drag: None,
            pen_popup: false,
            eraser_popup: false,
            clear_notice: false,
            notice: None,
            pending_import: None,
            palm: palm::PalmGuard::new(),
            palm_last: None,
            close_pending: false,
        }
    }

    /// 窗口是否打开。
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// 打开窗口：恢复上次内容与当前页，只重置交互状态。
    pub fn open(&mut self) {
        if self.open {
            return;
        }
        self.open = true;
        self.reset_interaction();
        log::info!(
            "黑板窗口已打开：恢复 {} 页笔记（当前第 {} 页）",
            self.board.page_count(),
            self.board.current_index() + 1
        );
    }

    /// 关闭窗口：解除掌拒子类化并重置交互状态，笔记内容保留。
    pub fn close(&mut self) {
        if self.open {
            log::info!("黑板窗口已关闭：保留 {} 页笔记", self.board.page_count());
        }
        self.open = false;
        self.reset_interaction();
        self.palm.uninstall();
    }

    /// 重置交互状态（模式 / 拖动 / 浮层 / 提示 / 选择），不动画板内容。
    fn reset_interaction(&mut self) {
        self.mode = Mode::Pen;
        self.drag = None;
        self.pen_popup = false;
        self.eraser_popup = false;
        self.clear_notice = false;
        self.notice = None;
        self.pending_import = None;
        self.palm_last = None;
        self.close_pending = false;
        self.board.clear_selection();
    }

    /// 每帧绘制窗口；返回配置是否有变化。
    pub fn ui(&mut self, ctx: &Context, cfg: &mut BlackboardConfig, paths: &Paths) -> bool {
        if !self.open {
            palm::set_settings(false, cfg.palm_area);
            return false;
        }
        // 掌拒只在笔迹模式下生效；开关与阈值每帧同步，回调据此判断
        palm::set_settings(
            self.mode == Mode::Pen && cfg.palm_mode == "area",
            cfg.palm_area,
        );

        let monitor = ctx
            .input(|input| input.viewport().monitor_size)
            .unwrap_or_else(|| vec2(FALLBACK_MONITOR[0], FALLBACK_MONITOR[1]));
        let spec = FloatingWindow::new(VIEWPORT_ID, WINDOW_TITLE, viewport_size(monitor))
            .transparent(false)
            .decorations(false)
            .resizable(false)
            .taskbar(false)
            .always_on_top(true)
            .position(pos2(0.0, 0.0));

        let mut changed = false;
        floating::show(ctx, &spec, |ctx, ui| {
            // 系统关闭请求（Alt+F4 等）与 Esc 只关闭黑板，不退出进程
            if ctx.input(|input| input.viewport().close_requested())
                || ctx.input(|input| input.key_pressed(egui::Key::Escape))
            {
                self.close_pending = true;
                return;
            }
            changed = self.draw_board(ctx, ui, cfg, paths);
        });

        if self.close_pending {
            self.close();
            ctx.request_repaint();
        }
        changed
    }

    /// 管理器中的黑板设置分区。
    pub fn settings_ui(&mut self, ui: &mut Ui, cfg: &mut BlackboardConfig) {
        widgets::color_field(ui, "背景色", &mut cfg.background);
        widgets::color_field(ui, "笔迹颜色", &mut cfg.pen_color);

        widgets::labeled_row(ui, "笔迹粗细", "1 – 32", |ui| {
            ui.add(
                egui::Slider::new(&mut cfg.pen_width, PEN_WIDTH_RANGE.0..=PEN_WIDTH_RANGE.1)
                    .fixed_decimals(0)
                    .suffix(" px"),
            );
        });

        widgets::labeled_row(ui, "橡皮粗细", "8 – 80", |ui| {
            ui.add(
                egui::Slider::new(
                    &mut cfg.eraser_width,
                    ERASER_WIDTH_RANGE.0..=ERASER_WIDTH_RANGE.1,
                )
                .fixed_decimals(0)
                .suffix(" px"),
            );
        });

        widgets::labeled_row(
            ui,
            "掌拒识别",
            "笔迹模式下把大接触面积的触点当作橡皮",
            |ui| {
                let labels: Vec<&str> = PALM_MODES.iter().map(|(_, label)| *label).collect();
                let mut index = PALM_MODES
                    .iter()
                    .position(|(key, _)| *key == cfg.palm_mode)
                    .unwrap_or(0);
                if widgets::chip_dropdown(
                    ui,
                    "class_tools.blackboard.palm_mode",
                    &mut index,
                    &labels,
                ) {
                    cfg.palm_mode = PALM_MODES[index].0.to_string();
                }
            },
        );

        widgets::labeled_row(
            ui,
            "掌拒面积阈值",
            "接触面积（物理像素平方）达到该值视为手掌",
            |ui| {
                ui.add(
                    egui::Slider::new(&mut cfg.palm_area, PALM_AREA_RANGE.0..=PALM_AREA_RANGE.1)
                        .logarithmic(true)
                        .fixed_decimals(0),
                );
            },
        );

        ui.add_space(6.0);
        ui.label(
            RichText::new(
                "工具条：选择（拖框选中，在选框内拖动可整体移动）、笔迹、橡皮、漫游（拖动平移当前页）；\
                 再次点击已激活的「笔迹」或「橡皮」可打开颜色与粗细设置。新建页插入到末尾，\
                 上一页/下一页在边界处禁用。笔记在程序运行期间保留，关闭窗口或停用模块都不会丢失；\
                 右上角可把笔记导出为 JSON（data\\blackboard）或从文件导入。",
            )
            .small()
            .color(theme::TEXT_WEAK),
        );
    }

    /// 绘制整个黑板窗口。
    fn draw_board(
        &mut self,
        ctx: &Context,
        ui: &mut Ui,
        cfg: &mut BlackboardConfig,
        paths: &Paths,
    ) -> bool {
        let rect = ui.max_rect();
        let footer = footer_rect(rect);
        // 掌拒：视口就绪后挂接子类化（失败只禁用掌拒并记录日志）
        self.palm.ensure_installed();

        // 1. 先处理输入（改动画板数据），再统一绘制，避免一帧延迟
        let hover = self.handle_canvas(ctx, rect, footer, cfg);

        // 2. 背景 + 笔迹 + 选择框 + 橡皮光标
        let painter = ui.painter().clone();
        painter.rect_filled(
            rect,
            CornerRadius::ZERO,
            widgets::parse_color(&cfg.background),
        );
        self.paint_page(&painter);
        self.paint_selection(&painter);
        if let Some((position, kind)) = hover {
            match kind {
                PreviewKind::Pen => paint_pen_cursor(&painter, position, cfg),
                PreviewKind::Eraser => {
                    painter.circle_stroke(
                        position,
                        eraser_radius(cfg),
                        Stroke::new(1.5_f32, Color32::from_white_alpha(150)),
                    );
                }
            }
        }

        // 3. 工具条 / 翻页 / 退出，4. 配置浮层，5. 右上角笔记操作
        self.paint_footer(ui, rect, footer);
        let changed = self.paint_popup(ui, rect, footer, cfg);
        self.paint_notes(ui, rect, paths);
        changed
    }

    /// 处理画布输入，返回光标预览位置与类型（仅笔迹 / 橡皮模式且指针在画布上）。
    fn handle_canvas(
        &mut self,
        ctx: &Context,
        rect: Rect,
        footer: Rect,
        cfg: &BlackboardConfig,
    ) -> Option<(Pos2, PreviewKind)> {
        let pan = self.board.pan();
        let popup = self.popup_rect(rect, footer);
        let action = action_rect(rect);
        let confirm = self
            .pending_import
            .as_ref()
            .map(|_| confirm_panel_rect(rect));
        let blocked = |position: Pos2| {
            footer.contains(position)
                || popup.is_some_and(|area| area.contains(position))
                || action.contains(position)
                || confirm.is_some_and(|area| area.contains(position))
        };

        // 笔迹模式下每帧把掌拒缓冲中的触点当作橡皮轨迹
        let mut erased = false;
        if self.mode == Mode::Pen {
            erased = self.apply_palm(cfg, ctx.pixels_per_point());
        }

        let pointer = ctx.input(|input| input.pointer.interact_pos());
        let pressed = ctx.input(|input| input.pointer.primary_pressed());
        let down = ctx.input(|input| input.pointer.primary_down());

        if pressed {
            if let Some(position) = pointer {
                if !blocked(position) {
                    if popup.is_some() {
                        // 点击画布先关闭浮层，避免误画
                        self.close_popups();
                    } else {
                        self.begin_drag(cfg, position, pan);
                    }
                }
            }
        }

        match (self.drag, pointer, down) {
            (Some(_), Some(position), true) => {
                self.advance_drag(position, cfg, pan);
                ctx.request_repaint();
            }
            (Some(_), _, false) => self.finish_drag(),
            _ => {}
        }

        if erased {
            ctx.request_repaint();
        }

        let hover = pointer.filter(|position| rect.contains(*position) && !blocked(*position));
        match self.mode {
            Mode::Pen => hover.map(|position| (position, PreviewKind::Pen)),
            Mode::Eraser => hover.map(|position| (position, PreviewKind::Eraser)),
            Mode::Select | Mode::Pan => None,
        }
    }

    /// 按下：按当前工具开始一次拖动。
    fn begin_drag(&mut self, cfg: &BlackboardConfig, screen: Pos2, pan: Vec2) {
        let point = screen - pan;
        log::debug!(
            "黑板按下：工具 {}，画板坐标 ({:.1}, {:.1})",
            self.mode.label(),
            point.x,
            point.y
        );
        self.drag = match self.mode {
            Mode::Pen => {
                let width = cfg.pen_width.clamp(PEN_WIDTH_RANGE.0, PEN_WIDTH_RANGE.1);
                let stroke =
                    InkStroke::new(vec![point], widgets::parse_color(&cfg.pen_color), width);
                self.board.add_stroke(stroke).map(|_| Drag::Pen)
            }
            Mode::Eraser => {
                self.board.erase_at(point, eraser_radius(cfg));
                Some(Drag::Erase { last: point })
            }
            Mode::Select => {
                if self
                    .board
                    .selection()
                    .is_some_and(|area| area.contains(point))
                {
                    Some(Drag::Move { last: point })
                } else {
                    // 点击空白：清除旧选择并开始新选框
                    self.board.clear_selection();
                    Some(Drag::Select {
                        start: point,
                        current: point,
                    })
                }
            }
            Mode::Pan => Some(Drag::Pan { last: screen }),
        };
    }

    /// 拖动中：按工具更新画板。
    fn advance_drag(&mut self, screen: Pos2, cfg: &BlackboardConfig, pan: Vec2) {
        let point = screen - pan;
        match self.drag {
            Some(Drag::Pen) => {
                if let Some(stroke) = self.board.page_mut().strokes.last_mut() {
                    let far_enough = stroke
                        .points
                        .last()
                        .is_none_or(|last| last.distance(point) >= MIN_POINT_DISTANCE);
                    if far_enough {
                        stroke.points.push(point);
                    }
                }
            }
            Some(Drag::Erase { last }) => {
                self.board.erase_path(&[last, point], eraser_radius(cfg));
                self.drag = Some(Drag::Erase { last: point });
            }
            Some(Drag::Select { start, .. }) => {
                self.board.rect_select(Rect::from_two_pos(start, point));
                self.drag = Some(Drag::Select {
                    start,
                    current: point,
                });
            }
            Some(Drag::Move { last }) => {
                self.board.move_selected(point - last);
                self.drag = Some(Drag::Move { last: point });
            }
            Some(Drag::Pan { last }) => {
                self.board.pan_by(screen - last);
                self.drag = Some(Drag::Pan { last: screen });
            }
            None => {}
        }
    }

    /// 松开：收尾当前拖动。
    fn finish_drag(&mut self) {
        match self.drag.take() {
            Some(Drag::Pen) => {
                // 单点笔迹补成两点，保证能画出圆点并被橡皮切分
                if let Some(stroke) = self.board.page_mut().strokes.last_mut() {
                    log::debug!("黑板笔迹结束：{} 个采样点", stroke.points.len());
                    if stroke.points.len() == 1 {
                        let point = stroke.points[0];
                        stroke.points.push(point);
                    }
                }
            }
            Some(Drag::Select { start, current }) => {
                let area = Rect::from_two_pos(start, current);
                if area.width() < MIN_SELECT_SIZE || area.height() < MIN_SELECT_SIZE {
                    self.board.clear_selection();
                } else {
                    self.board.rect_select(area);
                }
            }
            _ => {}
        }
    }

    /// 应用掌拒轨迹：连续触点作为橡皮轨迹擦除当前页。
    fn apply_palm(&mut self, cfg: &BlackboardConfig, ppp: f32) -> bool {
        let samples = palm::drain();
        if samples.is_empty() {
            return false;
        }
        let radius = eraser_radius(cfg);
        let pan = self.board.pan();
        for sample in samples {
            let point = sample.canvas_point(ppp, pan);
            match sample.phase {
                PalmPhase::Down => {
                    self.board.erase_at(point, radius);
                }
                PalmPhase::Update => {
                    let from = self.palm_last.unwrap_or(point);
                    if from != point {
                        self.board.erase_path(&[from, point], radius);
                    }
                }
                PalmPhase::Up => {
                    let from = self.palm_last.unwrap_or(point);
                    self.board.erase_path(&[from, point], radius);
                    self.palm_last = None;
                    continue;
                }
            }
            self.palm_last = Some(point);
        }
        true
    }

    /// 切换工具：清除选择、结束拖动并关闭配置浮层。
    fn set_mode(&mut self, mode: Mode) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        self.drag = None;
        self.close_popups();
        self.board.clear_selection();
        log::debug!("黑板工具切换为 {}", mode.label());
    }

    /// 关闭全部配置浮层。
    fn close_popups(&mut self) {
        self.pen_popup = false;
        self.eraser_popup = false;
        self.clear_notice = false;
    }

    /// 当前浮层区域（没有展开时返回 `None`）。
    fn popup_rect(&self, rect: Rect, footer: Rect) -> Option<Rect> {
        let size = if self.pen_popup {
            PEN_POPUP_SIZE
        } else if self.eraser_popup {
            ERASER_POPUP_SIZE
        } else {
            return None;
        };
        let size = vec2(size[0], size[1]);
        let min = pos2(
            rect.center().x - size.x * 0.5,
            footer.top() - POPUP_GAP - size.y,
        );
        Some(Rect::from_min_size(min, size))
    }

    /// 绘制当前页笔迹（选中笔迹加强调色描边）。
    fn paint_page(&self, painter: &egui::Painter) {
        let pan = self.board.pan();
        let selected = self.board.selected();
        for (index, stroke) in self.board.page().strokes.iter().enumerate() {
            if selected.contains(&index) {
                paint_stroke(
                    painter,
                    &stroke.points,
                    pan,
                    stroke.width + 6.0,
                    theme::ACCENT.gamma_multiply(0.65),
                );
            }
            paint_stroke(painter, &stroke.points, pan, stroke.width, stroke.color);
        }
    }

    /// 绘制选择框。
    fn paint_selection(&self, painter: &egui::Painter) {
        let Some(area) = self.board.selection() else {
            return;
        };
        let area = area.translate(self.board.pan());
        painter.rect_filled(
            area,
            CornerRadius::same(2),
            theme::ACCENT.gamma_multiply(0.18),
        );
        painter.rect_stroke(
            area,
            CornerRadius::same(2),
            Stroke::new(1.5_f32, theme::ACCENT),
            StrokeKind::Inside,
        );
    }

    /// 绘制底部工具条、翻页控件与退出按钮。
    fn paint_footer(&mut self, ui: &mut Ui, rect: Rect, footer: Rect) {
        // 左下角：退出黑板
        let exit = Rect::from_min_size(
            pos2(
                rect.left() + FOOTER_MARGIN,
                footer.center().y - EXIT_BUTTON_SIZE[1] * 0.5,
            ),
            vec2(EXIT_BUTTON_SIZE[0], EXIT_BUTTON_SIZE[1]),
        );
        if icon_text_button(
            ui,
            exit,
            "class_tools.blackboard.exit",
            Icon::Exit,
            "退出黑板",
            true,
        ) {
            self.close_pending = true;
        }

        // 底部中间：选择 / 笔迹 / 橡皮 / 漫游
        let size = vec2(TOOL_BUTTON_SIZE[0], TOOL_BUTTON_SIZE[1]);
        let total = size.x * Mode::ALL.len() as f32 + TOOL_BUTTON_GAP * 3.0;
        let mut left = rect.center().x - total * 0.5;
        let top = footer.center().y - size.y * 0.5;
        for (mode, icon) in Mode::ALL {
            let area = Rect::from_min_size(pos2(left, top), size);
            let active = self.mode == mode;
            if bar_button(ui, area, mode.id(), icon, mode.label(), active) {
                if active {
                    // 再次点击已激活的工具：打开对应配置浮层
                    match mode {
                        Mode::Pen => {
                            self.pen_popup = !self.pen_popup;
                            self.eraser_popup = false;
                        }
                        Mode::Eraser => {
                            self.eraser_popup = !self.eraser_popup;
                            self.pen_popup = false;
                            if !self.eraser_popup {
                                self.clear_notice = false;
                            }
                        }
                        _ => {}
                    }
                } else {
                    self.set_mode(mode);
                }
            }
            left += size.x + TOOL_BUTTON_GAP;
        }

        // 右下角：新建页 / 上一页 / 页码 / 下一页
        let page_button = vec2(PAGE_BUTTON_SIZE[0], PAGE_BUTTON_SIZE[1]);
        let new_page = vec2(NEW_PAGE_BUTTON_SIZE[0], NEW_PAGE_BUTTON_SIZE[1]);
        let total = new_page.x
            + PAGE_GAP
            + page_button.x
            + PAGE_GAP
            + PAGE_LABEL_WIDTH
            + PAGE_GAP
            + page_button.x;
        let mut left = rect.right() - FOOTER_MARGIN - total;
        let top = footer.center().y - page_button.y * 0.5;

        if icon_text_button(
            ui,
            Rect::from_min_size(pos2(left, top), new_page),
            "class_tools.blackboard.new_page",
            Icon::AddPage,
            "新建页",
            true,
        ) {
            self.board.new_page();
            self.clear_notice = false;
        }
        left += new_page.x + PAGE_GAP;

        let prev_enabled = self.board.current_index() > 0;
        if icon_text_button(
            ui,
            Rect::from_min_size(pos2(left, top), page_button),
            "class_tools.blackboard.prev_page",
            Icon::Prev,
            "上一页",
            prev_enabled,
        ) {
            self.board.prev_page();
            self.clear_notice = false;
        }
        left += page_button.x + PAGE_GAP;

        ui.painter().text(
            Rect::from_min_size(pos2(left, top), vec2(PAGE_LABEL_WIDTH, page_button.y)).center(),
            Align2::CENTER_CENTER,
            self.board.page_label(),
            FontId::proportional(13.0),
            BAR_TEXT,
        );
        left += PAGE_LABEL_WIDTH + PAGE_GAP;

        let next_enabled = self.board.current_index() + 1 < self.board.page_count();
        if icon_text_button(
            ui,
            Rect::from_min_size(pos2(left, top), page_button),
            "class_tools.blackboard.next_page",
            Icon::Next,
            "下一页",
            next_enabled,
        ) {
            self.board.next_page();
            self.clear_notice = false;
        }
    }

    /// 绘制笔迹 / 橡皮配置浮层；返回配置是否变化。
    fn paint_popup(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        footer: Rect,
        cfg: &mut BlackboardConfig,
    ) -> bool {
        let Some(area) = self.popup_rect(rect, footer) else {
            return false;
        };
        let pen_mode = self.pen_popup;

        let painter = ui.painter().clone();
        painter.rect_filled(area, CornerRadius::same(10), theme::PANEL);
        painter.rect_stroke(
            area,
            CornerRadius::same(10),
            Stroke::new(1.0_f32, theme::BORDER),
            StrokeKind::Inside,
        );

        let inner = area.shrink(POPUP_PADDING);
        let mut changed = false;
        ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
            ui.set_width(inner.width());
            ui.vertical(|ui| {
                let title = if pen_mode {
                    "笔迹颜色与粗细"
                } else {
                    "橡皮粗细"
                };
                ui.label(RichText::new(title).strong().size(13.0).color(theme::TEXT));
                ui.add_space(6.0);

                if pen_mode {
                    paint_pen_preview(ui, inner.width(), cfg);
                    ui.add_space(6.0);

                    let current = widgets::parse_color(&cfg.pen_color);
                    ui.horizontal(|ui| {
                        for color in PRESET_COLORS {
                            if color_swatch(ui, color, color == current) {
                                cfg.pen_color = widgets::color_to_hex(color);
                                changed = true;
                            }
                        }
                    });
                    ui.add_space(6.0);

                    let response = ui.add(
                        egui::Button::new(
                            RichText::new("自定义颜色…").size(12.0).color(theme::TEXT),
                        )
                        .min_size(vec2(inner.width(), 22.0)),
                    );
                    egui::Popup::menu(&response)
                        .id(Id::new("class_tools.blackboard.color"))
                        .show(|ui| {
                            let mut color = widgets::parse_color(&cfg.pen_color);
                            if egui::color_picker::color_picker_color32(
                                ui,
                                &mut color,
                                egui::color_picker::Alpha::Opaque,
                            ) {
                                cfg.pen_color = widgets::color_to_hex(color);
                                changed = true;
                            }
                        });
                    ui.add_space(6.0);

                    changed |= ui
                        .add(
                            egui::Slider::new(
                                &mut cfg.pen_width,
                                PEN_WIDTH_RANGE.0..=PEN_WIDTH_RANGE.1,
                            )
                            .fixed_decimals(0)
                            .suffix(" px"),
                        )
                        .changed();
                } else {
                    changed |= ui
                        .add(
                            egui::Slider::new(
                                &mut cfg.eraser_width,
                                ERASER_WIDTH_RANGE.0..=ERASER_WIDTH_RANGE.1,
                            )
                            .fixed_decimals(0)
                            .suffix(" px"),
                        )
                        .changed();
                    ui.add_space(4.0);
                    // 清空只作用于当前页：页结构与页码不变，其他页不受影响
                    let button = clear_page_button_rect(area);
                    if icon_text_button(
                        ui,
                        button,
                        "class_tools.blackboard.clear_page",
                        Icon::Trash,
                        "清空当前页",
                        true,
                    ) {
                        let cleared = self.board.clear_current_page();
                        self.clear_notice = true;
                        log::info!("黑板已清空当前页（{cleared} 条笔迹）");
                    }
                    if self.clear_notice {
                        ui.label(
                            RichText::new("已清空当前页")
                                .small()
                                .color(theme::TEXT_WEAK),
                        );
                    }
                }
            });
        });

        changed
    }

    /// 绘制右上角「导出笔记 / 导入笔记」按钮、操作提示与导入确认面板。
    fn paint_notes(&mut self, ui: &mut Ui, rect: Rect, paths: &Paths) {
        if icon_text_button(
            ui,
            export_button_rect(rect),
            "class_tools.blackboard.export",
            Icon::Save,
            "导出笔记",
            true,
        ) {
            self.export_dialog(paths);
        }
        if icon_text_button(
            ui,
            import_button_rect(rect),
            "class_tools.blackboard.import",
            Icon::Open,
            "导入笔记",
            true,
        ) {
            self.import_dialog();
        }

        self.paint_notice(ui, rect);
        self.paint_import_confirm(ui, rect);
    }

    /// 绘制最近一次导入 / 导出操作的提示（按钮组下方，右对齐）。
    fn paint_notice(&self, ui: &mut Ui, rect: Rect) {
        let Some(notice) = &self.notice else {
            return;
        };
        let color = if notice.error { NOTICE_ERROR } else { BAR_TEXT };
        let wrap = (rect.width() * 0.5).max(240.0);
        let galley =
            ui.painter()
                .layout(notice.text.clone(), FontId::proportional(13.0), color, wrap);
        let top = action_rect(rect).bottom() + NOTICE_GAP + 6.0;
        let position = pos2(rect.right() - FOOTER_MARGIN - galley.size().x - 10.0, top);
        let background = Rect::from_min_size(position, galley.size()).expand2(vec2(10.0, 6.0));
        let painter = ui.painter();
        painter.rect_filled(background, CornerRadius::same(8), BAR_FILL);
        painter.galley(position, galley, color);
    }

    /// 绘制导入确认面板（当前画板已有笔迹时先确认再覆盖）。
    fn paint_import_confirm(&mut self, ui: &mut Ui, rect: Rect) {
        let Some(path) = self.pending_import.clone() else {
            return;
        };
        let panel = confirm_panel_rect(rect);
        let painter = ui.painter().clone();
        painter.rect_filled(panel, CornerRadius::same(10), theme::PANEL);
        painter.rect_stroke(
            panel,
            CornerRadius::same(10),
            Stroke::new(1.0_f32, theme::BORDER),
            StrokeKind::Inside,
        );
        painter.text(
            pos2(panel.center().x, panel.top() + 24.0),
            Align2::CENTER_CENTER,
            "导入将覆盖当前笔记",
            FontId::proportional(14.0),
            theme::TEXT,
        );
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("所选文件");
        painter.text(
            pos2(panel.center().x, panel.top() + 46.0),
            Align2::CENTER_CENTER,
            format!("将替换为「{name}」"),
            FontId::proportional(12.0),
            theme::TEXT_WEAK,
        );

        let (confirm, cancel) = confirm_button_rects(panel);
        if icon_text_button(
            ui,
            confirm,
            "class_tools.blackboard.import_confirm",
            Icon::Check,
            "确认导入",
            true,
        ) {
            self.confirm_import();
        }
        if icon_text_button(
            ui,
            cancel,
            "class_tools.blackboard.import_cancel",
            Icon::Close,
            "取消",
            true,
        ) {
            self.cancel_import();
        }
    }

    /// 弹出保存对话框并导出笔记（默认目录 `data\blackboard`）。
    fn export_dialog(&mut self, paths: &Paths) {
        let dir = match storage::export_dir(&paths.data_dir()) {
            Ok(dir) => dir,
            Err(err) => {
                log::warn!("黑板导出目录不可用：{err}");
                self.set_notice(format!("导出失败：{err}"), true);
                return;
            }
        };
        // 黑板全屏置顶会盖住系统对话框，打开期间临时隐藏
        let picked = with_blackboard_hidden(self.open, || {
            rfd::FileDialog::new()
                .set_title("导出黑板笔记")
                .add_filter("黑板笔记（JSON）", &["json"])
                .set_directory(&dir)
                .set_file_name(storage::default_file_name(chrono::Local::now()))
                .save_file()
        });
        let Some(path) = picked else {
            // 用户取消对话框：保持当前提示不变
            return;
        };
        self.export_to(&path);
    }

    /// 导出到指定路径（缺少扩展名时补 `.json`）。
    fn export_to(&mut self, path: &Path) {
        let path = with_json_extension(path);
        match storage::save_to(&path, &self.board, chrono::Local::now()) {
            Ok(()) => {
                log::info!(
                    "黑板笔记已导出：{}（{} 页）",
                    path.display(),
                    self.board.page_count()
                );
                self.set_notice(format!("已导出：{}", path.display()), false);
            }
            Err(err) => {
                log::warn!("黑板笔记导出失败：{}：{err}", path.display());
                self.set_notice(format!("导出失败：{err}"), true);
            }
        }
    }

    /// 弹出文件对话框并开始导入。
    fn import_dialog(&mut self) {
        // 黑板全屏置顶会盖住系统对话框，打开期间临时隐藏
        let picked = with_blackboard_hidden(self.open, || {
            rfd::FileDialog::new()
                .set_title("导入黑板笔记")
                .add_filter("黑板笔记（JSON）", &["json"])
                .pick_file()
        });
        let Some(path) = picked else {
            return;
        };
        self.prepare_import(path);
    }

    /// 已选中文件：当前画板有笔迹时进入确认状态，否则直接导入。
    fn prepare_import(&mut self, path: PathBuf) {
        self.drag = None;
        self.close_popups();
        if self.board.has_ink() {
            log::info!("黑板导入等待确认：{}", path.display());
            self.pending_import = Some(path);
        } else {
            self.import_from(&path);
        }
    }

    /// 确认覆盖：读取文件并替换当前画板。
    fn confirm_import(&mut self) {
        if let Some(path) = self.pending_import.take() {
            self.import_from(&path);
        }
    }

    /// 取消导入：只清除等待状态，笔记保持不变。
    fn cancel_import(&mut self) {
        if let Some(path) = self.pending_import.take() {
            log::info!("已取消黑板笔记导入：{}", path.display());
        }
    }

    /// 从文件导入：成功则替换画板并回到笔迹模式，失败只提示、不修改现有笔记。
    fn import_from(&mut self, path: &Path) {
        match storage::load_from(path) {
            Ok(board) => {
                self.board = board;
                self.board.clear_selection();
                self.mode = Mode::Pen;
                self.drag = None;
                self.close_popups();
                self.palm_last = None;
                log::info!(
                    "黑板笔记已导入：{}（{} 页）",
                    path.display(),
                    self.board.page_count()
                );
                self.set_notice(format!("已导入：{}", path.display()), false);
            }
            Err(err) => {
                log::warn!("黑板笔记导入失败：{}：{err}", path.display());
                self.set_notice(format!("导入失败：{err}"), true);
            }
        }
    }

    /// 更新操作提示。
    fn set_notice(&mut self, text: String, error: bool) {
        self.notice = Some(Notice { text, error });
    }
}

/// 当前工具模式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// 选择。
    Select,
    /// 笔迹。
    Pen,
    /// 橡皮。
    Eraser,
    /// 漫游。
    Pan,
}

impl Mode {
    /// 工具条按钮顺序与图标。
    const ALL: [(Mode, Icon); 4] = [
        (Mode::Select, Icon::Cursor),
        (Mode::Pen, Icon::Pen),
        (Mode::Eraser, Icon::Eraser),
        (Mode::Pan, Icon::Pan),
    ];

    /// 显示名。
    fn label(self) -> &'static str {
        match self {
            Mode::Select => "选择",
            Mode::Pen => "笔迹",
            Mode::Eraser => "橡皮",
            Mode::Pan => "漫游",
        }
    }

    /// 交互 id。
    fn id(self) -> &'static str {
        match self {
            Mode::Select => "class_tools.blackboard.select",
            Mode::Pen => "class_tools.blackboard.pen",
            Mode::Eraser => "class_tools.blackboard.eraser",
            Mode::Pan => "class_tools.blackboard.pan",
        }
    }
}

/// 画布上的光标预览类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PreviewKind {
    /// 笔迹：按当前笔径绘制圆形线框。
    Pen,
    /// 橡皮：按当前橡皮半径绘制圆形线框。
    Eraser,
}

/// 进行中的拖动（画板坐标；漫游使用屏幕坐标）。
#[derive(Clone, Copy, Debug, PartialEq)]
enum Drag {
    /// 绘制笔迹。
    Pen,
    /// 橡皮擦除。
    Erase { last: Pos2 },
    /// 拖框选择。
    Select { start: Pos2, current: Pos2 },
    /// 整体移动选中笔迹。
    Move { last: Pos2 },
    /// 平移视图。
    Pan { last: Pos2 },
}

/// 导入 / 导出操作的结果提示。
struct Notice {
    /// 提示文本。
    text: String,
    /// 是否为错误提示（红色显示）。
    error: bool,
}

/// 右上角笔记按钮组区域（导出 + 导入）。
fn action_rect(rect: Rect) -> Rect {
    let total = ACTION_BUTTON_SIZE[0] * 2.0 + ACTION_GAP;
    Rect::from_min_size(
        pos2(
            rect.right() - FOOTER_MARGIN - total,
            rect.top() + FOOTER_MARGIN,
        ),
        vec2(total, ACTION_BUTTON_SIZE[1]),
    )
}

/// 导出按钮区域。
fn export_button_rect(rect: Rect) -> Rect {
    let bar = action_rect(rect);
    Rect::from_min_size(bar.min, vec2(ACTION_BUTTON_SIZE[0], ACTION_BUTTON_SIZE[1]))
}

/// 导入按钮区域。
fn import_button_rect(rect: Rect) -> Rect {
    let bar = action_rect(rect);
    Rect::from_min_size(
        pos2(bar.left() + ACTION_BUTTON_SIZE[0] + ACTION_GAP, bar.top()),
        vec2(ACTION_BUTTON_SIZE[0], ACTION_BUTTON_SIZE[1]),
    )
}

/// 导入确认面板区域（笔记按钮组下方，水平居中）。
fn confirm_panel_rect(rect: Rect) -> Rect {
    let top = action_rect(rect).bottom() + NOTICE_GAP * 2.0;
    let size = vec2(CONFIRM_PANEL_SIZE[0], CONFIRM_PANEL_SIZE[1]);
    Rect::from_min_size(pos2(rect.center().x - size.x * 0.5, top), size)
}

/// 导入确认面板内的「确认导入」「取消」按钮区域。
fn confirm_button_rects(panel: Rect) -> (Rect, Rect) {
    let size = vec2(CONFIRM_BUTTON_SIZE[0], CONFIRM_BUTTON_SIZE[1]);
    let total = size.x * 2.0 + CONFIRM_BUTTON_GAP;
    let left = panel.center().x - total * 0.5;
    let top = panel.bottom() - POPUP_PADDING - size.y;
    (
        Rect::from_min_size(pos2(left, top), size),
        Rect::from_min_size(pos2(left + size.x + CONFIRM_BUTTON_GAP, top), size),
    )
}

/// 补全 `.json` 扩展名（保存对话框允许用户省略后缀）。
fn with_json_extension(path: &Path) -> PathBuf {
    if path.extension().is_some() {
        path.to_path_buf()
    } else {
        path.with_extension("json")
    }
}

/// 按标题定位本进程的黑板窗口（同名但属于其它进程的窗口不算）。
fn find_blackboard_window() -> Option<HWND> {
    let title = HSTRING::from(WINDOW_TITLE);
    // SAFETY: 仅查询窗口，类名为空表示不限；标题在调用期间有效。
    let hwnd = unsafe { FindWindowW(PCWSTR::null(), &title) }.ok()?;
    let mut process = 0u32;
    // SAFETY: 输出参数指向栈上 u32。
    unsafe { GetWindowThreadProcessId(hwnd, Some(std::ptr::addr_of_mut!(process))) };
    // SAFETY: 无参数、无副作用的查询。
    if process != unsafe { GetCurrentProcessId() } {
        return None;
    }
    Some(hwnd)
}

/// 在系统文件对话框打开期间临时隐藏黑板窗口，返回前恢复置顶显示。
///
/// 黑板全屏且始终置顶，`rfd` 的文件对话框会被压在后面无法操作，
/// 因此在打开对话框前 [`ShowWindow`]`(SW_HIDE)`，对话框关闭（确认或取消）
/// 后重新显示并置顶。对话框是模态的，期间用户无法操作黑板界面，
/// 因此用参数 `open` 传入打开前的窗口状态：窗口已关闭时不强制显示。
///
/// 找不到本进程的黑板窗口时直接执行 `f`，不影响对话框本身。
fn with_blackboard_hidden<R>(open: bool, f: impl FnOnce() -> R) -> R {
    let Some(hwnd) = find_blackboard_window() else {
        return f();
    };
    // SAFETY: hwnd 已校验属于本进程，仅切换本窗口的可见性。
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
    log::debug!("为文件对话框临时隐藏黑板窗口");

    let result = f();

    if open {
        // SAFETY: 同上；恢复显示时不抢焦点，并重新置顶且保持位置与尺寸。
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
        log::debug!("文件对话框已关闭，恢复黑板窗口");
    }
    result
}

/// 黑板视口尺寸：覆盖整块显示器，但右下各留 1 像素。
///
/// 窗口矩形正好等于显示器矩形时，Windows 会按“全屏”处理（DWM 全屏优化），
/// 在本机有限的 OpenGL 环境下会导致窗口只在创建时呈现一帧、之后不再刷新；
/// 留 1 像素既避开该路径，视觉上仍是整屏覆盖。
fn viewport_size(monitor: Vec2) -> Vec2 {
    vec2((monitor.x - 1.0).max(1.0), (monitor.y - 1.0).max(1.0))
}

/// 底部工具条区域。
fn footer_rect(rect: Rect) -> Rect {
    Rect::from_min_size(
        pos2(rect.left(), rect.bottom() - FOOTER_HEIGHT),
        vec2(rect.width(), FOOTER_HEIGHT),
    )
}

/// 橡皮配置浮层内“清空当前页”按钮区域（浮层底部整行）。
fn clear_page_button_rect(area: Rect) -> Rect {
    let inner = area.shrink(POPUP_PADDING);
    Rect::from_min_size(
        pos2(inner.left(), inner.bottom() - POPUP_BUTTON_HEIGHT),
        vec2(inner.width(), POPUP_BUTTON_HEIGHT),
    )
}

/// 橡皮半径（配置值的半径形式）。
fn eraser_radius(cfg: &BlackboardConfig) -> f32 {
    cfg.eraser_width
        .clamp(ERASER_WIDTH_RANGE.0, ERASER_WIDTH_RANGE.1)
        * 0.5
}

/// 笔迹悬停光圈半径（笔迹宽度的一半，最小 1.5 像素）。
fn pen_cursor_radius(cfg: &BlackboardConfig) -> f32 {
    (cfg.pen_width.clamp(PEN_WIDTH_RANGE.0, PEN_WIDTH_RANGE.1) * 0.5).max(1.5)
}

/// 笔迹悬停光圈颜色：优先使用当前笔色并乘约 0.85 的透明度；
/// 与背景亮度过于接近时改用反差更大的白色或黑色，保证光标在任意配色下可见。
fn pen_cursor_color(cfg: &BlackboardConfig) -> Color32 {
    let pen = widgets::parse_color(&cfg.pen_color);
    let background = widgets::parse_color(&cfg.background);
    let luma = |color: Color32| {
        (0.2126 * f32::from(color.r())
            + 0.7152 * f32::from(color.g())
            + 0.0722 * f32::from(color.b()))
            / 255.0
    };
    if (luma(pen) - luma(background)).abs() < 0.25 {
        if luma(background) < 0.5 {
            Color32::from_white_alpha(217)
        } else {
            Color32::from_black_alpha(217)
        }
    } else {
        pen.gamma_multiply(0.85)
    }
}

/// 绘制笔迹模式的悬停预览：当前笔径的圆形线框 + 圆心 2 像素小点。
fn paint_pen_cursor(painter: &egui::Painter, position: Pos2, cfg: &BlackboardConfig) {
    let color = pen_cursor_color(cfg);
    let radius = pen_cursor_radius(cfg);
    painter.circle_stroke(position, radius, Stroke::new(1.5_f32, color));
    painter.circle_filled(position, 1.0, color);
}

/// 在笔迹配置浮层内绘制当前颜色与粗细的示例笔迹。
fn paint_pen_preview(ui: &mut Ui, width: f32, cfg: &BlackboardConfig) {
    let (area, _) = ui.allocate_exact_size(vec2(width, PEN_PREVIEW_HEIGHT), Sense::hover());
    let painter = ui.painter();
    let corner = CornerRadius::same(6);
    painter.rect_filled(area, corner, Color32::from_black_alpha(45));
    painter.rect_stroke(
        area,
        corner,
        Stroke::new(1.0_f32, theme::BORDER),
        StrokeKind::Inside,
    );
    // 按实际粗细绘制；预览区高度有限，超过可用高度的极粗笔迹夹紧到预览区内
    let width = cfg.pen_width.clamp(PEN_WIDTH_RANGE.0, PEN_WIDTH_RANGE.1);
    let stroke_width = width.clamp(1.0, PEN_PREVIEW_HEIGHT - 2.0);
    let color = widgets::parse_color(&cfg.pen_color);
    let inset = stroke_width * 0.5 + 4.0;
    let y = area.center().y;
    paint_stroke(
        painter,
        &[pos2(area.left() + inset, y), pos2(area.right() - inset, y)],
        Vec2::ZERO,
        stroke_width,
        color,
    );
}

/// 绘制一条笔迹：线段 + 端点圆，形成圆头效果。
fn paint_stroke(
    painter: &egui::Painter,
    points: &[Pos2],
    offset: Vec2,
    width: f32,
    color: Color32,
) {
    if points.is_empty() {
        return;
    }
    let width = width.max(0.5);
    let shifted: Vec<Pos2> = points.iter().map(|point| *point + offset).collect();
    for pair in shifted.windows(2) {
        painter.line_segment([pair[0], pair[1]], Stroke::new(width, color));
    }
    for point in &shifted {
        painter.circle_filled(*point, width * 0.5, color);
    }
}

/// 绘制一个工具按钮（图标 + 文字），返回是否被点击。
fn bar_button(ui: &mut Ui, area: Rect, id: &str, icon: Icon, label: &str, active: bool) -> bool {
    let response = ui.interact(area, Id::new(id), Sense::click());
    let painter = ui.painter();

    let fill = if active {
        theme::ACCENT
    } else if response.hovered() {
        BAR_HOVER
    } else {
        BAR_FILL
    };
    let text = if active { Color32::WHITE } else { BAR_TEXT };

    painter.rect_filled(area, CornerRadius::same(10), fill);
    if !active {
        painter.rect_stroke(
            area,
            CornerRadius::same(10),
            Stroke::new(1.0_f32, Color32::from_white_alpha(40)),
            StrokeKind::Inside,
        );
    }
    let icon_rect = Rect::from_center_size(area.center() - vec2(0.0, 8.0), Vec2::splat(ICON_SIZE));
    icons::paint(painter, icon_rect, icon, text, 1.7);
    painter.text(
        area.center() + vec2(0.0, 14.0),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(11.0),
        text,
    );

    response.clicked()
}

/// 绘制一个图标 + 文字按钮，返回是否被点击（禁用时不高亮、不响应）。
fn icon_text_button(
    ui: &mut Ui,
    area: Rect,
    id: &str,
    icon: Icon,
    text: &str,
    enabled: bool,
) -> bool {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let response = ui.interact(area, Id::new(id), sense);
    let painter = ui.painter();

    let (fill, color) = if !enabled {
        (Color32::from_black_alpha(55), BAR_TEXT_DISABLED)
    } else if response.hovered() {
        (BAR_HOVER, Color32::from_white_alpha(245))
    } else {
        (BAR_FILL, BAR_TEXT)
    };

    painter.rect_filled(area, CornerRadius::same(8), fill);

    // 图标与文字作为一个整体在按钮内居中
    let galley = painter.layout_no_wrap(text.to_owned(), FontId::proportional(13.0), color);
    let gap = ICON_TEXT_GAP;
    let total = TEXT_BUTTON_ICON_SIZE + gap + galley.size().x;
    let left = area.center().x - total * 0.5;
    let icon_rect = Rect::from_center_size(
        pos2(left + TEXT_BUTTON_ICON_SIZE * 0.5, area.center().y),
        Vec2::splat(TEXT_BUTTON_ICON_SIZE),
    );
    icons::paint(painter, icon_rect, icon, color, 1.7);
    painter.galley(
        pos2(
            icon_rect.right() + gap,
            area.center().y - galley.size().y * 0.5,
        ),
        galley,
        color,
    );

    enabled && response.clicked()
}

/// 绘制一个预设颜色圆点，返回是否被点击。
fn color_swatch(ui: &mut Ui, color: Color32, selected: bool) -> bool {
    let (area, response) = ui.allocate_exact_size(Vec2::splat(SWATCH_SIZE), Sense::click());
    let painter = ui.painter();
    let radius = SWATCH_SIZE * 0.5 - 2.0;
    painter.circle_filled(area.center(), radius, color);
    if selected {
        painter.circle_stroke(
            area.center(),
            radius + 1.0,
            Stroke::new(2.0_f32, theme::ACCENT),
        );
    } else if response.hovered() {
        painter.circle_stroke(
            area.center(),
            radius + 1.0,
            Stroke::new(1.0_f32, Color32::from_white_alpha(130)),
        );
    }
    response.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_paths(name: &str) -> Paths {
        let root = std::env::temp_dir().join(format!(
            "classtools-blackboard-{}-{}",
            name,
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("创建测试目录");
        let paths = Paths::at(root);
        paths.ensure_all().expect("创建运行目录");
        paths
    }

    #[test]
    fn open_and_close_toggle_window() {
        let mut tool = BlackboardTool::new();
        assert!(!tool.is_open(), "默认不打开窗口");

        tool.open();
        assert!(tool.is_open());
        tool.close();
        assert!(!tool.is_open());
    }

    #[test]
    fn reopening_keeps_notes_and_current_page() {
        let mut tool = BlackboardTool::new();
        tool.open();
        tool.board.add_stroke(InkStroke::new(
            vec![pos2(0.0, 0.0), pos2(10.0, 10.0)],
            Color32::WHITE,
            4.0,
        ));
        tool.board.pan_by(vec2(12.0, -6.0));
        tool.board.new_page();
        tool.board.add_stroke(InkStroke::new(
            vec![pos2(5.0, 5.0), pos2(15.0, 5.0)],
            Color32::WHITE,
            8.0,
        ));
        tool.set_mode(Mode::Pan);
        tool.board
            .rect_select(Rect::from_min_max(pos2(0.0, 0.0), pos2(20.0, 20.0)));

        tool.close();
        assert_eq!(tool.board.page_count(), 2, "关闭窗口不清空笔记");

        tool.open();
        assert_eq!(tool.board.page_count(), 2, "重新打开保留全部页面");
        assert_eq!(tool.board.current_index(), 1, "恢复上次的当前页");
        assert_eq!(tool.board.page().strokes.len(), 1);
        assert_eq!(tool.board.pages()[0].strokes.len(), 1);
        assert_eq!(
            tool.board.pages()[0].pan,
            vec2(12.0, -6.0),
            "各页平移量一并保留"
        );
        assert_eq!(tool.mode, Mode::Pen, "重新打开回到笔迹模式");
        assert!(tool.board.selected().is_empty(), "选择状态被清除");
        assert_eq!(tool.board.selection(), None);
        assert_eq!(tool.drag, None);
        assert!(!tool.pen_popup && !tool.eraser_popup);
        assert!(tool.pending_import.is_none());
    }

    #[test]
    fn module_stop_and_start_keeps_notes() {
        // 模块停用 / 启用由 class_tools 模块调用 close / open，二者都不清空笔记
        let mut tool = BlackboardTool::new();
        tool.open();
        tool.board.add_stroke(InkStroke::new(
            vec![pos2(1.0, 2.0), pos2(3.0, 4.0)],
            Color32::WHITE,
            4.0,
        ));

        for _ in 0..3 {
            tool.close();
            assert_eq!(tool.board.page().strokes.len(), 1, "停用模块不丢笔记");
            tool.open();
        }
        assert_eq!(tool.board.page().strokes.len(), 1);
        assert_eq!(tool.board.page().strokes[0].points.len(), 2);
    }

    /// 准备一个两页的笔记画板（用于导入测试）。
    fn two_page_board() -> Board {
        let mut board = Board::new();
        board.add_stroke(InkStroke::new(
            vec![pos2(100.0, 50.0), pos2(160.0, 90.0)],
            Color32::WHITE,
            6.0,
        ));
        board.new_page();
        board.add_stroke(InkStroke::new(
            vec![pos2(10.0, 10.0), pos2(20.0, 20.0)],
            Color32::WHITE,
            2.0,
        ));
        board
    }

    /// 在临时目录的 `data\blackboard` 写出一个笔记文件。
    fn write_note(paths: &Paths, name: &str, board: &Board) -> PathBuf {
        let dir = storage::export_dir(&paths.data_dir()).expect("创建导出目录");
        let path = dir.join(name);
        storage::save_to(&path, board, chrono::Local::now()).expect("写入笔记文件");
        path
    }

    #[test]
    fn export_to_file_reports_notice() {
        let paths = temp_paths("export");
        let mut tool = BlackboardTool::new();
        tool.open();
        tool.board.add_stroke(InkStroke::new(
            vec![pos2(0.0, 0.0), pos2(10.0, 10.0)],
            Color32::WHITE,
            4.0,
        ));
        let dir = storage::export_dir(&paths.data_dir()).expect("创建导出目录");
        let path = dir.join("note.json");

        tool.export_to(&path);
        assert!(path.is_file(), "导出应写出文件");
        let notice = tool.notice.as_ref().expect("导出后应有提示");
        assert!(!notice.error);
        assert!(
            notice.text.starts_with("已导出："),
            "提示应包含结果：{}",
            notice.text
        );

        let restored = storage::load_from(&path).expect("读回导出文件");
        assert_eq!(restored.page().strokes.len(), 1);
    }

    #[test]
    fn export_adds_json_extension_and_reports_failure() {
        let paths = temp_paths("export-ext");
        let mut tool = BlackboardTool::new();
        tool.open();
        let dir = storage::export_dir(&paths.data_dir()).expect("创建导出目录");

        let path = dir.join("无扩展名");
        tool.export_to(&path);
        assert!(dir.join("无扩展名.json").is_file(), "缺少扩展名时补 .json");

        // 目标不是目录：写临时文件失败，应给出错误提示且不 panic
        let blocked = dir.join("note.json");
        std::fs::create_dir_all(&blocked).expect("创建同名目录");
        tool.export_to(&blocked);
        let notice = tool.notice.as_ref().expect("失败后应有提示");
        assert!(notice.error);
        assert!(notice.text.starts_with("导出失败："), "{}", notice.text);
    }

    #[test]
    fn import_asks_for_confirmation_when_board_has_ink() {
        let paths = temp_paths("import-confirm");
        let file = write_note(&paths, "incoming.json", &two_page_board());
        let mut tool = BlackboardTool::new();
        tool.open();
        tool.board.add_stroke(InkStroke::new(
            vec![pos2(0.0, 0.0), pos2(1.0, 1.0)],
            Color32::WHITE,
            4.0,
        ));

        tool.prepare_import(file.clone());
        assert_eq!(
            tool.pending_import.as_deref(),
            Some(file.as_path()),
            "已有笔迹时应先等待确认"
        );
        assert_eq!(tool.board.page().strokes.len(), 1, "确认前不替换笔记");

        // 取消：笔记与状态都保持不变
        tool.cancel_import();
        assert!(tool.pending_import.is_none());
        assert_eq!(tool.board.page().strokes.len(), 1);

        // 确认：替换为文件内容
        tool.prepare_import(file.clone());
        tool.confirm_import();
        assert!(tool.pending_import.is_none());
        assert_eq!(tool.board.page_count(), 2, "确认后替换为导入内容");
        assert_eq!(tool.board.pages()[0].strokes[0].width, 6.0);
        assert_eq!(tool.mode, Mode::Pen);
        let notice = tool.notice.as_ref().expect("导入成功应提示");
        assert!(!notice.error);
        assert!(notice.text.starts_with("已导入："));
    }

    #[test]
    fn import_replaces_empty_board_without_confirmation() {
        let paths = temp_paths("import-direct");
        let file = write_note(&paths, "incoming.json", &two_page_board());
        let mut tool = BlackboardTool::new();
        tool.open();
        tool.set_mode(Mode::Eraser);

        tool.prepare_import(file);
        assert!(tool.pending_import.is_none(), "空画板无需确认");
        assert_eq!(tool.board.page_count(), 2);
        assert_eq!(tool.mode, Mode::Pen, "导入后回到笔迹模式");
    }

    #[test]
    fn failed_import_keeps_existing_notes() {
        let paths = temp_paths("import-bad");
        let dir = storage::export_dir(&paths.data_dir()).expect("创建导出目录");

        let mut tool = BlackboardTool::new();
        tool.open();
        tool.board.add_stroke(InkStroke::new(
            vec![pos2(0.0, 0.0), pos2(2.0, 2.0)],
            Color32::WHITE,
            4.0,
        ));

        // 非法 JSON
        let bad = dir.join("bad.json");
        std::fs::write(&bad, "{ 这不是 JSON").expect("写入坏文件");
        tool.prepare_import(bad);
        tool.confirm_import();
        assert_eq!(tool.board.page().strokes.len(), 1, "导入失败不破坏原笔记");
        let notice = tool.notice.as_ref().expect("失败应提示");
        assert!(notice.error);
        assert!(notice.text.starts_with("导入失败："), "{}", notice.text);

        // 文件不存在
        tool.prepare_import(dir.join("missing.json"));
        tool.confirm_import();
        assert_eq!(tool.board.page().strokes.len(), 1);
        assert!(tool.notice.as_ref().is_some_and(|notice| notice.error));
    }

    #[test]
    fn notes_buttons_render_without_panic() {
        let paths = temp_paths("notes-ui");
        let mut tool = BlackboardTool::new();
        tool.open();
        tool.set_notice("已导出：C:\\data\\blackboard\\note.json".to_string(), false);
        tool.pending_import = Some(PathBuf::from("C:\\data\\blackboard\\note.json"));
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 720.0));
        let ctx = Context::default();

        let _ = ctx.run(raw_input(Vec::new()), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
                    tool.paint_notes(ui, rect, &paths);
                });
            });
        });
        // 仅绘制不改变状态
        assert!(tool.pending_import.is_some());
        assert!(tool.notice.is_some());
    }

    #[test]
    fn import_confirm_button_applies_import_through_real_input() {
        let paths = temp_paths("import-ui");
        let file = write_note(&paths, "incoming.json", &two_page_board());
        let mut tool = BlackboardTool::new();
        tool.open();
        tool.board.add_stroke(InkStroke::new(
            vec![pos2(0.0, 0.0), pos2(1.0, 1.0)],
            Color32::WHITE,
            4.0,
        ));
        tool.pending_import = Some(file);

        let rect = Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 720.0));
        let (confirm, _) = confirm_button_rects(confirm_panel_rect(rect));
        let center = confirm.center();
        let ctx = Context::default();

        let frame = |events: Vec<egui::Event>, tool: &mut BlackboardTool| {
            let _ = ctx.run(raw_input(events), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
                        tool.paint_notes(ui, rect, &paths);
                    });
                });
            });
        };
        frame(Vec::new(), &mut tool);
        frame(
            vec![egui::Event::PointerMoved(center), press_event(center)],
            &mut tool,
        );
        frame(vec![release_event(center)], &mut tool);

        assert!(tool.pending_import.is_none(), "点击确认后应结束等待");
        assert_eq!(tool.board.page_count(), 2, "确认按钮应完成导入");
    }

    #[test]
    fn note_buttons_do_not_overlap_toolbar_or_page_controls() {
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 720.0));
        let bar = action_rect(rect);
        let footer = footer_rect(rect);

        assert!(!bar.intersects(footer), "笔记按钮不应压住底部工具条");
        assert!(rect.contains_rect(bar), "笔记按钮应在窗口内");
        assert_eq!(bar.width(), ACTION_BUTTON_SIZE[0] * 2.0 + ACTION_GAP);
        assert!(
            !export_button_rect(rect).intersects(import_button_rect(rect)),
            "两个按钮不重叠"
        );

        let panel = confirm_panel_rect(rect);
        assert!(!panel.intersects(footer), "确认面板不应压住工具条");
        assert!(!panel.intersects(bar), "确认面板在按钮组下方");
        let (confirm, cancel) = confirm_button_rects(panel);
        assert!(panel.contains_rect(confirm));
        assert!(panel.contains_rect(cancel));
        assert!(!confirm.intersects(cancel));

        // 不同分辨率下同样不越界
        for size in [vec2(800.0, 600.0), vec2(2560.0, 1440.0)] {
            let rect = Rect::from_min_size(Pos2::ZERO, size);
            assert!(rect.contains_rect(action_rect(rect)));
            assert!(!action_rect(rect).intersects(footer_rect(rect)));
        }
    }

    #[test]
    fn json_extension_is_added_when_missing() {
        assert_eq!(
            with_json_extension(Path::new("C:\\a\\note")),
            PathBuf::from("C:\\a\\note.json")
        );
        assert_eq!(
            with_json_extension(Path::new("C:\\a\\note.json")),
            PathBuf::from("C:\\a\\note.json")
        );
    }

    #[test]
    fn blackboard_window_lookup_ignores_other_processes() {
        // 无头测试进程没有标题为「黑板」的窗口，查找应安全返回 None
        assert!(find_blackboard_window().is_none());
    }

    #[test]
    fn hidden_helper_still_runs_dialog_closure() {
        // 找不到黑板窗口时直接执行闭包，且只执行一次
        let mut runs = 0;
        let value = with_blackboard_hidden(true, || {
            runs += 1;
            42
        });
        assert_eq!(value, 42);
        assert_eq!(runs, 1);
        // 窗口已关闭（open = false）时同样不抛错
        assert_eq!(with_blackboard_hidden(false, || "ok"), "ok");
    }

    #[test]
    fn switching_tools_clears_selection() {
        let mut tool = BlackboardTool::new();
        tool.open();
        tool.board.add_stroke(InkStroke::new(
            vec![pos2(0.0, 0.0), pos2(20.0, 20.0)],
            Color32::WHITE,
            4.0,
        ));
        tool.board
            .rect_select(Rect::from_min_max(pos2(-1.0, -1.0), pos2(30.0, 30.0)));
        assert_eq!(tool.board.selected().len(), 1);

        tool.set_mode(Mode::Eraser);
        assert!(tool.board.selected().is_empty());
        assert_eq!(tool.board.selection(), None);
        assert_eq!(tool.mode, Mode::Eraser);
    }

    #[test]
    fn pen_drag_draws_single_stroke() {
        let mut tool = BlackboardTool::new();
        tool.open();
        tool.set_mode(Mode::Pen);
        let cfg = BlackboardConfig::default();

        tool.begin_drag(&cfg, pos2(10.0, 10.0), Vec2::ZERO);
        tool.advance_drag(pos2(30.0, 20.0), &cfg, Vec2::ZERO);
        tool.advance_drag(pos2(50.0, 40.0), &cfg, Vec2::ZERO);
        tool.finish_drag();

        assert_eq!(tool.board.page().strokes.len(), 1);
        let stroke = &tool.board.page().strokes[0];
        assert_eq!(stroke.points.len(), 3);
        assert_eq!(stroke.color, Color32::WHITE);
        assert_eq!(stroke.width, cfg.pen_width);
        assert_eq!(tool.drag, None);

        // 单点笔迹补成两点，保证能画圆点
        tool.begin_drag(&cfg, pos2(100.0, 100.0), Vec2::ZERO);
        tool.finish_drag();
        assert_eq!(tool.board.page().strokes.len(), 2);
        assert_eq!(tool.board.page().strokes[1].points.len(), 2);
    }

    #[test]
    fn pen_respects_view_pan() {
        let mut tool = BlackboardTool::new();
        tool.open();
        tool.set_mode(Mode::Pen);
        let cfg = BlackboardConfig::default();
        tool.board.pan_by(Vec2::new(100.0, 50.0));

        tool.begin_drag(&cfg, pos2(150.0, 150.0), tool.board.pan());
        tool.advance_drag(pos2(200.0, 200.0), &cfg, tool.board.pan());
        tool.finish_drag();

        let points = &tool.board.page().strokes[0].points;
        assert_eq!(points[0], pos2(50.0, 100.0), "屏幕坐标应扣除视图平移");
        assert_eq!(points[1], pos2(100.0, 150.0));
    }

    #[test]
    fn eraser_drag_erases_current_page() {
        let mut tool = BlackboardTool::new();
        tool.open();
        tool.set_mode(Mode::Pen);
        let cfg = BlackboardConfig::default();

        tool.begin_drag(&cfg, pos2(0.0, 0.0), Vec2::ZERO);
        for x in (5..=100).step_by(5) {
            tool.advance_drag(pos2(x as f32, 0.0), &cfg, Vec2::ZERO);
        }
        tool.finish_drag();
        assert_eq!(tool.board.page().strokes.len(), 1);

        // 默认橡皮直径 24（半径 12）：中间擦断成两段
        tool.set_mode(Mode::Eraser);
        tool.begin_drag(&cfg, pos2(50.0, 0.0), Vec2::ZERO);
        assert_eq!(tool.board.page().strokes.len(), 2, "橡皮点把笔迹擦断成两段");
        tool.finish_drag();

        // 继续擦除剩余两段
        tool.begin_drag(&cfg, pos2(0.0, 0.0), Vec2::ZERO);
        tool.advance_drag(pos2(100.0, 0.0), &cfg, Vec2::ZERO);
        tool.finish_drag();
        assert_eq!(tool.board.page().strokes.len(), 0, "整条笔迹应被擦除");
    }

    #[test]
    fn pan_drag_moves_view_only() {
        let mut tool = BlackboardTool::new();
        tool.open();
        tool.set_mode(Mode::Pan);
        let cfg = BlackboardConfig::default();
        tool.board.add_stroke(InkStroke::new(
            vec![pos2(0.0, 0.0), pos2(10.0, 0.0)],
            Color32::WHITE,
            4.0,
        ));
        let before = tool.board.page().strokes[0].points.clone();

        tool.begin_drag(&cfg, pos2(200.0, 200.0), tool.board.pan());
        tool.advance_drag(pos2(240.0, 230.0), &cfg, tool.board.pan());
        tool.advance_drag(pos2(250.0, 250.0), &cfg, tool.board.pan());
        tool.finish_drag();

        assert_eq!(tool.board.pan(), Vec2::new(50.0, 50.0));
        assert_eq!(
            tool.board.page().strokes[0].points,
            before,
            "漫游不修改笔迹坐标"
        );
    }

    #[test]
    fn select_drag_moves_selected_strokes() {
        let mut tool = BlackboardTool::new();
        tool.open();
        tool.set_mode(Mode::Select);
        let cfg = BlackboardConfig::default();
        tool.board.add_stroke(InkStroke::new(
            vec![pos2(10.0, 10.0), pos2(20.0, 20.0)],
            Color32::WHITE,
            4.0,
        ));

        // 框选
        tool.begin_drag(&cfg, pos2(0.0, 0.0), Vec2::ZERO);
        tool.advance_drag(pos2(40.0, 40.0), &cfg, Vec2::ZERO);
        tool.finish_drag();
        assert_eq!(tool.board.selected().len(), 1);

        // 在选框内拖动整体移动
        tool.begin_drag(&cfg, pos2(20.0, 20.0), Vec2::ZERO);
        tool.advance_drag(pos2(30.0, 35.0), &cfg, Vec2::ZERO);
        tool.finish_drag();
        assert_eq!(
            tool.board.page().strokes[0].points,
            vec![pos2(20.0, 25.0), pos2(30.0, 35.0)]
        );

        // 点击空白清除选择
        tool.begin_drag(&cfg, pos2(600.0, 600.0), Vec2::ZERO);
        tool.finish_drag();
        assert!(tool.board.selected().is_empty());
        assert_eq!(tool.board.selection(), None);
    }

    #[test]
    fn closed_window_does_not_draw() {
        let paths = temp_paths("closed");
        let mut tool = BlackboardTool::new();
        let mut cfg = BlackboardConfig::default();
        let ctx = Context::default();
        let mut changed = true;
        let _ = ctx.run(Default::default(), |ctx| {
            changed = tool.ui(ctx, &mut cfg, &paths);
        });
        assert!(!changed, "未打开时不应改动配置");
        assert!(!tool.is_open());
    }

    #[test]
    fn open_window_draws_without_panic() {
        let paths = temp_paths("draw");
        let mut tool = BlackboardTool::new();
        tool.open();
        let mut cfg = BlackboardConfig::default();
        let ctx = Context::default();
        let mut changed = true;
        let _ = ctx.run(Default::default(), |ctx| {
            changed = tool.ui(ctx, &mut cfg, &paths);
        });
        assert!(!changed, "仅绘制不应改动配置");
        assert!(tool.is_open(), "关闭请求只在系统触发时生效");
    }

    #[test]
    fn settings_page_renders_without_panic() {
        let mut tool = BlackboardTool::new();
        let mut cfg = BlackboardConfig::default();
        let ctx = Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                tool.settings_ui(ui, &mut cfg);
            });
        });
        assert_eq!(cfg, BlackboardConfig::default(), "仅绘制不应改动配置");
    }

    /// 构造一帧原始输入（屏幕矩形固定为 1280×720）。
    fn raw_input(events: Vec<egui::Event>) -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 720.0))),
            events,
            ..Default::default()
        }
    }

    /// 鼠标按下事件。
    fn press_event(position: Pos2) -> egui::Event {
        egui::Event::PointerButton {
            pos: position,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        }
    }

    /// 鼠标抬起事件。
    fn release_event(position: Pos2) -> egui::Event {
        egui::Event::PointerButton {
            pos: position,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        }
    }

    #[test]
    fn pointer_drag_draws_through_real_input() {
        let paths = temp_paths("pointer-pen");
        let mut tool = BlackboardTool::new();
        tool.open();
        let mut cfg = BlackboardConfig::default();
        let ctx = Context::default();

        let start = pos2(300.0, 200.0);
        let _ = ctx.run(
            raw_input(vec![egui::Event::PointerMoved(start), press_event(start)]),
            |ctx| {
                tool.ui(ctx, &mut cfg, &paths);
            },
        );
        assert_eq!(tool.board.page().strokes.len(), 1, "按下即开始一条笔迹");

        let _ = ctx.run(
            raw_input(vec![egui::Event::PointerMoved(pos2(420.0, 320.0))]),
            |ctx| {
                tool.ui(ctx, &mut cfg, &paths);
            },
        );
        let _ = ctx.run(raw_input(vec![release_event(pos2(420.0, 320.0))]), |ctx| {
            tool.ui(ctx, &mut cfg, &paths);
        });

        let stroke = &tool.board.page().strokes[0];
        assert!(stroke.points.len() >= 2, "拖动应产生多个采样点");
        assert_eq!(stroke.points[0], start);
        assert_eq!(tool.drag, None, "松开后拖动应结束");
    }

    #[test]
    fn pointer_drag_erases_through_real_input() {
        let paths = temp_paths("pointer-eraser");
        let mut tool = BlackboardTool::new();
        tool.open();
        tool.set_mode(Mode::Pen);
        let mut cfg = BlackboardConfig::default();
        let ctx = Context::default();

        // 先画一条水平线
        let start = pos2(200.0, 300.0);
        let _ = ctx.run(
            raw_input(vec![egui::Event::PointerMoved(start), press_event(start)]),
            |ctx| {
                tool.ui(ctx, &mut cfg, &paths);
            },
        );
        for x in (220..=600).step_by(20) {
            let _ = ctx.run(
                raw_input(vec![egui::Event::PointerMoved(pos2(x as f32, 300.0))]),
                |ctx| {
                    tool.ui(ctx, &mut cfg, &paths);
                },
            );
        }
        let _ = ctx.run(raw_input(vec![release_event(pos2(600.0, 300.0))]), |ctx| {
            tool.ui(ctx, &mut cfg, &paths);
        });
        let count = tool.board.page().strokes.len();
        assert_eq!(count, 1);

        // 橡皮擦过中部，笔迹应被切分
        tool.set_mode(Mode::Eraser);
        let _ = ctx.run(
            raw_input(vec![
                egui::Event::PointerMoved(pos2(400.0, 300.0)),
                press_event(pos2(400.0, 300.0)),
            ]),
            |ctx| {
                tool.ui(ctx, &mut cfg, &paths);
            },
        );
        let _ = ctx.run(raw_input(vec![release_event(pos2(400.0, 300.0))]), |ctx| {
            tool.ui(ctx, &mut cfg, &paths);
        });
        assert_eq!(tool.board.page().strokes.len(), 2, "橡皮点把水平线擦成两段");
    }

    #[test]
    fn toolbar_buttons_switch_mode_through_real_input() {
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 720.0));
        let footer = footer_rect(rect);
        let mut tool = BlackboardTool::new();
        tool.open();

        // 工具条居中：4 个 64×52 按钮、间距 8；橡皮是第 3 个
        let eraser = pos2(
            rect.center().x - 140.0 + 2.0 * (64.0 + TOOL_BUTTON_GAP) + 32.0,
            footer.center().y,
        );
        let ctx = Context::default();

        // 先空绘一帧，让 egui 记录控件矩形（交互快照来自上一帧）
        let frame = |events: Vec<egui::Event>, tool: &mut BlackboardTool| {
            let _ = ctx.run(raw_input(events), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
                        tool.paint_footer(ui, rect, footer);
                    });
                });
            });
        };
        frame(Vec::new(), &mut tool);
        frame(
            vec![egui::Event::PointerMoved(eraser), press_event(eraser)],
            &mut tool,
        );
        frame(vec![release_event(eraser)], &mut tool);
        assert_eq!(tool.mode, Mode::Eraser, "点击橡皮按钮应切换工具");

        // 再次点击已激活的橡皮按钮：打开粗细浮层
        frame(
            vec![egui::Event::PointerMoved(eraser), press_event(eraser)],
            &mut tool,
        );
        frame(vec![release_event(eraser)], &mut tool);
        assert!(tool.eraser_popup, "再次点击已激活的橡皮应打开粗细浮层");
    }

    #[test]
    fn eraser_popup_clear_page_button_clears_current_page() {
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 720.0));
        let footer = footer_rect(rect);
        let mut tool = BlackboardTool::new();
        tool.open();
        tool.set_mode(Mode::Eraser);
        tool.eraser_popup = true;
        for y in [10.0_f32, 100.0] {
            tool.board.add_stroke(InkStroke::new(
                vec![pos2(10.0, y), pos2(60.0, y)],
                Color32::WHITE,
                4.0,
            ));
        }

        let area = tool.popup_rect(rect, footer).expect("橡皮浮层应已展开");
        let center = clear_page_button_rect(area).center();
        let ctx = Context::default();
        let mut cfg = BlackboardConfig::default();

        let frame =
            |events: Vec<egui::Event>, tool: &mut BlackboardTool, cfg: &mut BlackboardConfig| {
                let _ = ctx.run(raw_input(events), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
                            tool.paint_popup(ui, rect, footer, cfg);
                        });
                    });
                });
            };

        // 先空绘一帧让 egui 记录控件矩形，再按下与松开完成一次点击
        frame(Vec::new(), &mut tool, &mut cfg);
        frame(
            vec![egui::Event::PointerMoved(center), press_event(center)],
            &mut tool,
            &mut cfg,
        );
        frame(vec![release_event(center)], &mut tool, &mut cfg);

        assert!(tool.board.page().strokes.is_empty(), "当前页笔迹应被清空");
        assert!(tool.clear_notice, "清空后应给出状态提示");
        assert_eq!(tool.board.page_label(), "1 / 1", "页码不变");
    }

    #[test]
    fn mode_metadata_is_stable() {
        assert_eq!(Mode::ALL.len(), 4);
        assert_eq!(Mode::ALL[0].0, Mode::Select);
        assert_eq!(Mode::ALL[3].0, Mode::Pan);
        assert_eq!(Mode::Pen.label(), "笔迹");
        assert_ne!(Mode::Pen.id(), Mode::Eraser.id());
    }

    #[test]
    fn viewport_covers_monitor_without_matching_it_exactly() {
        // 与显示器矩形完全一致会触发 Windows 全屏优化，导致窗口不再刷新
        assert_eq!(viewport_size(vec2(1920.0, 1080.0)), vec2(1919.0, 1079.0));
        // 极端情况不会得到 0 或负尺寸
        assert_eq!(viewport_size(vec2(1.0, 1.0)), vec2(1.0, 1.0));
    }

    #[test]
    fn footer_keeps_controls_inside_window() {
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 720.0));
        let footer = footer_rect(rect);
        assert_eq!(footer.bottom(), rect.bottom());
        assert_eq!(footer.height(), FOOTER_HEIGHT);
        // 工具按钮与翻页控件都在工具条内
        assert!(footer.center().y > footer.top() && footer.center().y < footer.bottom());
    }

    #[test]
    fn pen_hover_reports_preview_only_on_unblocked_canvas() {
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 720.0));
        let footer = footer_rect(rect);
        let cfg = BlackboardConfig::default();
        let mut tool = BlackboardTool::new();
        tool.open();
        let ctx = Context::default();

        let hover = |tool: &mut BlackboardTool, position: Pos2| {
            let mut result = None;
            let _ = ctx.run(
                raw_input(vec![egui::Event::PointerMoved(position)]),
                |ctx| {
                    result = tool.handle_canvas(ctx, rect, footer, &cfg);
                },
            );
            result
        };

        let point = pos2(400.0, 300.0);
        assert_eq!(
            hover(&mut tool, point),
            Some((point, PreviewKind::Pen)),
            "笔迹模式在画布上应返回圆形线框预览位置"
        );
        assert_eq!(
            hover(&mut tool, footer.center()),
            None,
            "工具条上不显示预览"
        );
        assert_eq!(hover(&mut tool, action_rect(rect).center()), None);
        assert_eq!(
            hover(&mut tool, pos2(rect.right() + 5.0, 300.0)),
            None,
            "窗口外不显示预览"
        );

        // 浮层展开时浮层区域阻挡预览
        tool.pen_popup = true;
        let popup = tool.popup_rect(rect, footer).expect("笔迹浮层应展开");
        assert_eq!(hover(&mut tool, popup.center()), None);
        tool.pen_popup = false;

        // 导入确认面板同样阻挡预览
        tool.pending_import = Some(PathBuf::from("note.json"));
        let confirm = confirm_panel_rect(rect);
        assert_eq!(hover(&mut tool, confirm.center()), None);
        tool.pending_import = None;

        // 橡皮保持原有圆环预览
        tool.set_mode(Mode::Eraser);
        assert_eq!(hover(&mut tool, point), Some((point, PreviewKind::Eraser)));

        // 选择 / 漫游不显示预览
        tool.set_mode(Mode::Select);
        assert_eq!(hover(&mut tool, point), None);
        tool.set_mode(Mode::Pan);
        assert_eq!(hover(&mut tool, point), None);
    }

    #[test]
    fn pen_popup_preview_renders_without_panic() {
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 720.0));
        let footer = footer_rect(rect);
        let mut tool = BlackboardTool::new();
        tool.open();
        tool.pen_popup = true;
        let ctx = Context::default();

        // 覆盖最细、默认与最粗（超过预览区可用高度，需夹紧）三种笔径
        for width in [PEN_WIDTH_RANGE.0, 8.0, PEN_WIDTH_RANGE.1] {
            let mut cfg = BlackboardConfig {
                pen_width: width,
                pen_color: "#FFE06B".to_string(),
                ..Default::default()
            };
            let mut changed = true;
            let _ = ctx.run(raw_input(Vec::new()), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
                        changed = tool.paint_popup(ui, rect, footer, &mut cfg);
                    });
                });
            });
            assert!(!changed, "仅绘制示例笔迹预览不应改动配置");
            assert!(tool.pen_popup, "绘制浮层不应改变展开状态");
        }
    }

    #[test]
    fn popups_stay_inside_window_and_above_footer() {
        for size in [
            vec2(800.0, 600.0),
            vec2(1280.0, 720.0),
            vec2(2560.0, 1440.0),
        ] {
            let rect = Rect::from_min_size(Pos2::ZERO, size);
            let footer = footer_rect(rect);
            let mut tool = BlackboardTool::new();
            tool.open();

            tool.pen_popup = true;
            let pen = tool.popup_rect(rect, footer).expect("笔迹浮层应展开");
            assert_eq!(pen.size(), vec2(PEN_POPUP_SIZE[0], PEN_POPUP_SIZE[1]));
            assert!(!pen.intersects(footer), "笔迹浮层不应压住工具条");
            assert!(rect.contains_rect(pen), "笔迹浮层不应超出窗口");

            tool.pen_popup = false;
            tool.eraser_popup = true;
            let eraser = tool.popup_rect(rect, footer).expect("橡皮浮层应展开");
            assert!(!eraser.intersects(footer), "橡皮浮层不应压住工具条");
            assert!(rect.contains_rect(eraser), "橡皮浮层不应超出窗口");
        }
    }
}
