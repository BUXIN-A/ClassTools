//! 班级抽取工具：数据源选择、分类筛选、滚动抽取与非重复记录。
//!
//! 窗口为自绘深色圆角面板（固定 560×660、无系统边框、显示任务栏按钮），
//! 标题栏提供拖动（`StartDrag`）、最小化与关闭；系统关闭请求同样只隐藏窗口。
//!
//! 布局自上而下：数据源行 → 选项行（含“保留抽取结果”） → 分类选择 → 结果框 → 底部操作与状态行。
//! 抽取时结果框按“单次抽取人数”显示滚动姓名（每 70ms 刷新一次，允许重复）；
//! 手动停止或 3 秒到达后显示最终结果（单次不重复），并把 id 写入
//! `temp\class_tools\state.json`，非重复模式下据此排除已抽取学生。
//!
//! 抽取结果是否跨窗口保留由配置 `keep_result` 决定：为真时关闭窗口不清空结果框，
//! 再次打开仍显示上次结果；为假时关闭即清空。已抽取名单始终按数据源持久化，
//! 只有“重置”才清空。
//!
//! 对外接口（`new` / `is_open` / `open` / `close` / `ui` / `settings_ui`）保持不变：
//! [`PickerTool::ui`] 每帧绘制窗口并返回配置是否变化，由班级工具模块统一保存配置。

mod data;
mod draw;
mod state;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use egui::{
    Align, Color32, Context, CornerRadius, Layout, Rect, RichText, Sense, Stroke, StrokeKind, Ui,
    UiBuilder, ViewportCommand, pos2, vec2,
};

use crate::core::paths::Paths;
use crate::core::theme;
use crate::ui::floating::{self, FloatingWindow};
use crate::ui::widgets;

use super::config::{PICKER_COUNT_RANGE, PICKER_MODES, PickerConfig};
use data::{Student, StudentData};
use draw::Rng;
use state::PickerState;

/// 视口唯一标识。
const VIEWPORT_ID: &str = "class_tools.picker";
/// 窗口标题。
const WINDOW_TITLE: &str = "班级抽取";
/// 窗口宽度（逻辑像素）。
const WINDOW_WIDTH: f32 = 560.0;
/// 窗口高度（逻辑像素）。
const WINDOW_HEIGHT: f32 = 660.0;
/// 面板圆角。
const PANEL_RADIUS: u8 = 12;
/// 面板内边距。
const PADDING: f32 = 16.0;
/// 标题栏高度。
const HEADER_HEIGHT: f32 = 44.0;
/// 标题栏右侧按钮占用宽度（该区域不参与拖动）。
const BUTTONS_WIDTH: f32 = 72.0;
/// 标题栏按钮尺寸。
const TITLE_BUTTON_SIZE: [f32; 2] = [28.0, 24.0];
/// 分类选择区高度（超出后内部滚动）。
const FILTER_AREA_HEIGHT: f32 = 150.0;
/// 底部按钮与状态行预留高度。
const FOOTER_HEIGHT: f32 = 104.0;
/// 滚动姓名刷新间隔（60–80ms）。
const SCROLL_INTERVAL: Duration = Duration::from_millis(70);
/// 自动抽取等待时长。
const AUTO_STOP: Duration = Duration::from_secs(3);
/// 结果槽位高度。
const SLOT_HEIGHT: f32 = 38.0;
/// 结果框最多列数。
const SLOT_COLUMNS: usize = 4;

/// 抽取进行中的滚动状态。
struct Roll {
    /// 开始抽取时的候选快照（避免抽取过程中数据变化影响结果）。
    candidates: Vec<Student>,
    /// 结果槽位数（开始时的单次抽取人数）。
    slots: usize,
    /// 自动停止时刻；手动模式为 `None`。
    deadline: Option<Instant>,
}

/// 班级抽取工具。
pub struct PickerTool {
    /// 窗口是否打开。
    open: bool,
    /// 是否已向系统发送开始拖动命令。
    dragging: bool,
    /// 最近一次拿到的路径服务（设置页没有路径参数，这里缓存复用）。
    paths: Option<Paths>,
    /// `data\class` 下的数据源文件名。
    sources: Vec<String>,
    /// 数据源列表是否已扫描。
    sources_loaded: bool,
    /// 当前加载的名单。
    data: Option<StudentData>,
    /// 数据源加载错误。
    load_error: Option<String>,
    /// `data` 对应的配置 `source` 原文。
    loaded_for: Option<String>,
    /// 已抽取名单。
    state: PickerState,
    /// 已抽取名单是否已从磁盘读取。
    state_loaded: bool,
    /// 进行中的滚动抽取。
    roll: Option<Roll>,
    /// 滚动显示的姓名。
    rolling_names: Vec<String>,
    /// 最终结果姓名。
    results: Vec<String>,
    /// `results` 对应的数据源键（用于判断换数据源后是否需要清空结果）。
    results_source: Option<String>,
    /// 关闭窗口后是否保留抽取结果（每帧从配置同步，供 [`PickerTool::close`] 使用）。
    keep_result: bool,
    /// 状态提示（弱化颜色）。
    notice: String,
    /// 上次刷新滚动姓名的时刻。
    last_scroll: Option<Instant>,
    /// 抽取窗口使用的随机数生成器。
    rng: Rng,
    /// 设置页导入后待生效的数据源（设置页的配置副本不会回写，需在此落地）。
    pending_source: Option<String>,
    /// 设置页操作提示。
    settings_notice: Option<String>,
}

impl Default for PickerTool {
    fn default() -> Self {
        Self::new()
    }
}

impl PickerTool {
    /// 创建未打开的抽取工具。
    pub fn new() -> Self {
        Self {
            open: false,
            dragging: false,
            paths: None,
            sources: Vec::new(),
            sources_loaded: false,
            data: None,
            load_error: None,
            loaded_for: None,
            state: PickerState::default(),
            state_loaded: false,
            roll: None,
            rolling_names: Vec::new(),
            results: Vec::new(),
            results_source: None,
            keep_result: true,
            notice: String::new(),
            last_scroll: None,
            rng: Rng::from_entropy(),
            pending_source: None,
            settings_notice: None,
        }
    }

    /// 窗口是否打开。
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// 打开窗口：下次绘制时重新解析数据源。
    pub fn open(&mut self) {
        self.open = true;
        self.loaded_for = None;
        self.sources_loaded = false;
        log::info!("班级抽取窗口已打开");
    }

    /// 关闭窗口：结束进行中的滚动，避免后台继续刷新。
    ///
    /// 结果框按配置 `keep_result` 处理：保留时再次打开仍显示上次结果，
    /// 关闭时清空；已抽取名单不受影响（只有“重置”会清空）。
    pub fn close(&mut self) {
        if self.is_open() {
            log::info!("班级抽取窗口已关闭");
        }
        self.open = false;
        self.dragging = false;
        self.roll = None;
        self.rolling_names.clear();
        self.last_scroll = None;
        if !self.keep_result {
            self.results.clear();
            self.results_source = None;
        }
    }

    /// 每帧绘制窗口；返回配置是否有变化。
    pub fn ui(&mut self, ctx: &Context, cfg: &mut PickerConfig, paths: &Paths) -> bool {
        if self.paths.is_none() {
            self.paths = Some(paths.clone());
        }
        if !self.state_loaded {
            self.state = PickerState::load(paths);
            self.state_loaded = true;
        }

        let mut changed = false;
        // 设置页导入的名单：设置页拿到的是配置副本，统一在这里写回并由模块保存
        if let Some(source) = self.pending_source.take() {
            if cfg.source != source {
                cfg.source = source;
                changed = true;
            }
        }
        if !self.is_open() {
            return changed;
        }
        // 关闭窗口时按最新配置决定是否清空结果，这里每帧同步一次
        self.keep_result = cfg.keep_result;

        self.apply_deadline(cfg, paths);
        self.refresh_scroll();
        changed |= self.draw_window(ctx, cfg, paths);
        changed
    }

    /// 管理器中的班级抽取设置分区。
    pub fn settings_ui(&mut self, ui: &mut Ui, cfg: &mut PickerConfig) {
        let paths = match self.paths.clone() {
            Some(paths) => paths,
            None => {
                let paths = Paths::init();
                self.paths = Some(paths.clone());
                paths
            }
        };
        if !self.state_loaded {
            self.state = PickerState::load(&paths);
            self.state_loaded = true;
        }

        let dir = paths.data_sub("class");
        ui.label(
            RichText::new(format!("数据源目录：{}", dir.display()))
                .small()
                .color(theme::TEXT_WEAK),
        );

        let current = self
            .pending_source
            .clone()
            .unwrap_or_else(|| cfg.source.clone());
        let drawn = self.state.drawn_count(&current);
        let label = if current.trim().is_empty() {
            "当前数据源：未选择".to_string()
        } else {
            format!("当前数据源：{} · 已抽取 {drawn} 人", display_name(&current))
        };
        ui.label(RichText::new(label).color(theme::TEXT));

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui
                .button("导入名单到 data\\class…")
                .on_hover_text("复制 .csv / .json 到 data\\class，重名时自动追加序号")
                .clicked()
            {
                self.import_source(cfg, &paths);
                ui.ctx().request_repaint();
            }
            if ui.button("打开 data\\class 目录").clicked() {
                open_dir(&dir);
            }
        });
        ui.horizontal(|ui| {
            let key = self
                .pending_source
                .clone()
                .unwrap_or_else(|| cfg.source.clone());
            let enabled = !key.trim().is_empty();
            if ui
                .add_enabled(enabled, egui::Button::new("清空当前数据源抽取记录"))
                .clicked()
            {
                self.reset_state(&key, &paths);
                ui.ctx().request_repaint();
            }
        });

        if let Some(notice) = &self.settings_notice {
            ui.label(RichText::new(notice).small().color(theme::TEXT_WEAK));
        }
        ui.label(
            RichText::new(
                "CSV 首行表头需包含 id、name，其余列即分类维度；JSON 使用 data[].category[{info,value}]。",
            )
            .small()
            .color(theme::TEXT_WEAK),
        );
    }

    /// 到点自动结束抽取。
    fn apply_deadline(&mut self, cfg: &PickerConfig, paths: &Paths) {
        let expired = self
            .roll
            .as_ref()
            .and_then(|roll| roll.deadline)
            .is_some_and(|deadline| Instant::now() >= deadline);
        if expired {
            self.finish(cfg, paths);
        }
    }

    /// 按固定间隔刷新滚动姓名。
    fn refresh_scroll(&mut self) {
        let Some(roll) = &self.roll else {
            return;
        };
        if self
            .last_scroll
            .is_some_and(|last| last.elapsed() < SCROLL_INTERVAL)
        {
            return;
        }
        let pool: Vec<&Student> = roll.candidates.iter().collect();
        self.rolling_names = draw::scroll_names(&pool, roll.slots, &mut self.rng);
        self.last_scroll = Some(Instant::now());
    }

    /// 绘制整个窗口。
    fn draw_window(&mut self, ctx: &Context, cfg: &mut PickerConfig, paths: &Paths) -> bool {
        let spec =
            FloatingWindow::new(VIEWPORT_ID, WINDOW_TITLE, vec2(WINDOW_WIDTH, WINDOW_HEIGHT))
                .transparent(false)
                .decorations(false)
                .resizable(false)
                .taskbar(true);

        let mut changed = false;
        let mut close_requested = false;
        floating::show(ctx, &spec, |ctx, ui| {
            // 系统关闭请求（Alt+F4、任务栏关闭）只隐藏窗口，不退出程序
            if ctx.input(|input| input.viewport().close_requested()) {
                close_requested = true;
                return;
            }
            changed = self.draw_panel(ctx, ui, cfg, paths);
        });
        if close_requested {
            self.close();
        }
        changed
    }

    /// 绘制面板、标题栏与内容。
    fn draw_panel(
        &mut self,
        ctx: &Context,
        ui: &mut Ui,
        cfg: &mut PickerConfig,
        paths: &Paths,
    ) -> bool {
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

        if self.header(ctx, ui, header) {
            self.close();
            return false;
        }

        let mut changed = false;
        ui.scope_builder(UiBuilder::new().max_rect(body), |ui| {
            ui.vertical(|ui| {
                changed = self.body(ctx, ui, cfg, paths);
            });
        });
        changed
    }

    /// 标题栏：标题、最小化、关闭，空白处可拖动窗口。
    fn header(&mut self, ctx: &Context, ui: &mut Ui, rect: Rect) -> bool {
        let drag_rect =
            Rect::from_min_max(rect.min, pos2(rect.right() - BUTTONS_WIDTH, rect.bottom()));
        let response = ui.interact(
            drag_rect,
            egui::Id::new("class_tools.picker.header"),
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

        let mut closed = false;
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
                    if title_button(ui, "×", "关闭").clicked() {
                        closed = true;
                    }
                    if title_button(ui, "—", "最小化").clicked() {
                        ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                    }
                });
            });
        });
        closed
    }

    /// 内容区：数据源、选项、分类选择、结果框与底部操作。
    fn body(&mut self, ctx: &Context, ui: &mut Ui, cfg: &mut PickerConfig, paths: &Paths) -> bool {
        let mut changed = false;
        self.sync_sources(paths, cfg, &mut changed);
        self.sync_data(cfg, &mut changed);

        let rolling = self.roll.is_some();
        // 抽取过程中锁定数据源与筛选，避免候选池与滚动结果不一致
        ui.add_enabled_ui(!rolling, |ui| {
            changed |= self.source_row(ui, cfg);
        });
        ui.add_space(6.0);
        ui.add_enabled_ui(!rolling, |ui| {
            changed |= self.options_row(ui, cfg);
        });
        ui.add_space(6.0);
        ui.add_enabled_ui(!rolling, |ui| {
            changed |= self.filters_section(ui, cfg);
        });
        ui.add_space(6.0);

        self.results_box(ui, cfg);
        ui.add_space(6.0);

        self.footer(ui, cfg, paths);
        if rolling && self.roll.is_none() {
            ctx.request_repaint();
        }
        if self.roll.is_some() {
            ctx.request_repaint_after(SCROLL_INTERVAL);
        }
        changed
    }

    /// 首次绘制时扫描数据源；未选择时自动选中第一个文件。
    fn sync_sources(&mut self, paths: &Paths, cfg: &mut PickerConfig, changed: &mut bool) {
        if !self.sources_loaded {
            self.sources = data::list_sources(paths);
            self.sources_loaded = true;
        }
        if cfg.source.trim().is_empty() {
            if let Some(first) = self.sources.first() {
                cfg.source = first.clone();
                *changed = true;
            }
        }
    }

    /// 数据源变化时重新解析名单。
    fn sync_data(&mut self, cfg: &mut PickerConfig, changed: &mut bool) {
        if self.loaded_for.as_deref() == Some(cfg.source.as_str()) {
            return;
        }
        self.loaded_for = Some(cfg.source.clone());
        self.data = None;
        self.load_error = None;
        self.roll = None;
        self.rolling_names.clear();
        // 只有换了数据源才丢弃旧结果：保留结果开关下重新打开同一数据源仍显示上次结果
        if self.results_source.as_deref() != Some(cfg.source.as_str()) {
            self.results.clear();
            self.results_source = None;
        }
        self.last_scroll = None;

        if cfg.source.trim().is_empty() {
            self.notice = "请选择数据源".to_string();
            return;
        }
        let Some(paths) = self.paths.clone() else {
            return;
        };
        match data::load_source(&paths, &cfg.source) {
            Ok(loaded) => {
                // 新数据源不存在的维度筛选会使命中恒为空，这里一并清理
                let dimensions = &loaded.dimensions;
                let before = cfg.filters.len();
                cfg.filters
                    .retain(|dimension, _| dimensions.iter().any(|item| item == dimension));
                if cfg.filters.len() != before {
                    *changed = true;
                }
                let count = loaded.students.len();
                self.data = Some(loaded);
                self.notice = format!("已加载 {count} 人");
            }
            Err(err) => {
                log::warn!("加载班级数据源失败：{err}");
                self.notice.clear();
                self.load_error = Some(err);
            }
        }
    }

    /// 数据源行：下拉列表、刷新、选择外部文件与摘要。
    fn source_row(&mut self, ui: &mut Ui, cfg: &mut PickerConfig) -> bool {
        let mut changed = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new("数据源").color(theme::TEXT));
            let current = if cfg.source.trim().is_empty() {
                "未选择".to_string()
            } else {
                display_name(&cfg.source)
            };
            egui::ComboBox::from_id_salt("class_tools.picker.source")
                .selected_text(current)
                .width(220.0)
                .show_ui(ui, |ui| {
                    if self.sources.is_empty() {
                        ui.label(
                            RichText::new("data\\class 下没有名单文件").color(theme::TEXT_WEAK),
                        );
                    }
                    for name in &self.sources {
                        if ui.selectable_label(cfg.source == *name, name).clicked()
                            && cfg.source != *name
                        {
                            cfg.source = name.clone();
                            changed = true;
                        }
                    }
                });
            if ui
                .button("刷新")
                .on_hover_text("重新扫描 data\\class 目录并重新解析当前名单")
                .clicked()
            {
                if let Some(paths) = self.paths.clone() {
                    self.sources = data::list_sources(&paths);
                    self.sources_loaded = true;
                    self.loaded_for = None;
                    self.notice = format!("已扫描到 {} 个数据源", self.sources.len());
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .button("选择文件…")
                    .on_hover_text("选择任意位置的 .csv / .json")
                    .clicked()
                {
                    if let Some(path) = pick_data_file() {
                        if let Some(text) = path.to_str() {
                            cfg.source = text.to_string();
                            changed = true;
                        }
                    }
                }
            });
        });

        ui.horizontal(|ui| {
            if let Some(error) = &self.load_error {
                ui.label(
                    RichText::new(error)
                        .small()
                        .color(ui.visuals().error_fg_color),
                );
            } else if let Some(data) = &self.data {
                ui.label(
                    RichText::new(format!(
                        "{} · {} 人 · {} 个分类",
                        data.source,
                        data.students.len(),
                        data.dimensions.len()
                    ))
                    .small()
                    .color(theme::TEXT_WEAK),
                );
            } else {
                ui.label(
                    RichText::new("未加载数据源")
                        .small()
                        .color(theme::TEXT_WEAK),
                );
            }
            let drawn = self.state.drawn_count(&cfg.source);
            if drawn > 0 {
                ui.label(
                    RichText::new(format!("已抽取 {drawn} 人"))
                        .small()
                        .color(theme::TEXT_WEAK),
                );
            }
        });
        changed
    }

    /// 选项行：是否重复抽取、抽取方式与单次人数。
    fn options_row(&mut self, ui: &mut Ui, cfg: &mut PickerConfig) -> bool {
        let mut changed = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new("重复抽取").color(theme::TEXT));
            if widgets::switch(ui, &mut cfg.allow_repeat) {
                changed = true;
            }
            ui.add_space(10.0);
            ui.label(RichText::new("抽取方式").color(theme::TEXT));
            let labels: Vec<&str> = PICKER_MODES.iter().map(|(_, label)| *label).collect();
            let mut index = PICKER_MODES
                .iter()
                .position(|(key, _)| *key == cfg.mode)
                .unwrap_or(0);
            if widgets::chip_dropdown(ui, "class_tools.picker.mode", &mut index, &labels) {
                cfg.mode = PICKER_MODES[index].0.to_string();
                changed = true;
            }
            ui.add_space(10.0);
            ui.label(RichText::new("人数").color(theme::TEXT));
            changed |= widgets::number_field(
                ui,
                "class_tools.picker.count",
                &mut cfg.count,
                PICKER_COUNT_RANGE.0,
                PICKER_COUNT_RANGE.1,
                1,
            );
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("保留抽取结果").color(theme::TEXT));
            if widgets::switch(ui, &mut cfg.keep_result) {
                changed = true;
            }
            ui.label(
                RichText::new("关闭窗口后再次打开仍显示上次结果")
                    .small()
                    .color(theme::TEXT_WEAK),
            );
        });
        changed
    }

    /// 分类选择：每个维度一个分组（两列），勾选结果写入 `cfg.filters`。
    fn filters_section(&mut self, ui: &mut Ui, cfg: &mut PickerConfig) -> bool {
        ui.label(RichText::new("分类选择").strong().color(theme::TEXT));
        ui.label(
            RichText::new("维度内取并集，维度间取交集；未勾选任何值表示该维度不限制")
                .small()
                .color(theme::TEXT_WEAK),
        );

        let dimensions: Vec<String> = self
            .data
            .as_ref()
            .map(|data| data.dimensions.clone())
            .unwrap_or_default();
        if dimensions.is_empty() {
            ui.label(
                RichText::new("当前数据源没有分类维度")
                    .small()
                    .color(theme::TEXT_WEAK),
            );
            return false;
        }

        let mut changed = false;
        egui::Frame::NONE
            .fill(theme::BACKGROUND)
            .corner_radius(CornerRadius::same(8))
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("class_tools.picker.filters")
                    .max_height(FILTER_AREA_HEIGHT)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.columns(2, |columns| {
                            for (position, dimension) in dimensions.iter().enumerate() {
                                let ui = &mut columns[position % 2];
                                let values = self
                                    .data
                                    .as_ref()
                                    .map(|data| data.dimension_values(dimension))
                                    .unwrap_or_default();
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(dimension).strong().color(theme::TEXT));
                                    if ui.small_button("全选").clicked() {
                                        cfg.filters.insert(dimension.clone(), values.clone());
                                        changed = true;
                                    }
                                    if ui.small_button("清空").clicked() {
                                        cfg.filters.remove(dimension);
                                        changed = true;
                                    }
                                });
                                for value in &values {
                                    let mut checked =
                                        cfg.filters.get(dimension).is_some_and(|selected| {
                                            selected.iter().any(|item| item == value)
                                        });
                                    if ui.checkbox(&mut checked, value).changed() {
                                        {
                                            let selected =
                                                cfg.filters.entry(dimension.clone()).or_default();
                                            if checked {
                                                selected.push(value.clone());
                                            } else {
                                                selected.retain(|item| item != value);
                                            }
                                        }
                                        if cfg.filters.get(dimension).is_some_and(Vec::is_empty) {
                                            cfg.filters.remove(dimension);
                                        }
                                        changed = true;
                                    }
                                }
                                ui.add_space(6.0);
                            }
                        });
                    });
            });
        changed
    }

    /// 结果框：槽位数等于单次抽取人数，滚动中显示随机姓名。
    fn results_box(&self, ui: &mut Ui, cfg: &PickerConfig) {
        let count = cfg.count.clamp(PICKER_COUNT_RANGE.0, PICKER_COUNT_RANGE.1) as usize;
        let rolling = self.roll.is_some();
        let names = if rolling {
            &self.rolling_names
        } else {
            &self.results
        };
        let height = (ui.available_height() - FOOTER_HEIGHT).max(96.0);

        egui::Frame::NONE
            .fill(theme::BACKGROUND)
            .corner_radius(CornerRadius::same(8))
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("class_tools.picker.results")
                    .max_height(height - 20.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let columns = count.clamp(1, SLOT_COLUMNS);
                        let width = ((ui.available_width() - 8.0 * (columns as f32 - 1.0))
                            / columns as f32)
                            .max(56.0);
                        for start in (0..count).step_by(columns) {
                            ui.horizontal(|ui| {
                                for index in start..(start + columns).min(count) {
                                    let text = names.get(index).map_or("—", String::as_str);
                                    slot(ui, width, text, rolling);
                                }
                            });
                            ui.add_space(6.0);
                        }
                    });
            });
    }

    /// 底部：开始/停止、重置与状态行。
    fn footer(&mut self, ui: &mut Ui, cfg: &PickerConfig, paths: &Paths) {
        let rolling = self.roll.is_some();
        ui.horizontal(|ui| {
            if rolling {
                if primary_button(ui, "停止").clicked() {
                    self.finish(cfg, paths);
                }
            } else if primary_button(ui, "开始抽取").clicked() {
                self.start(cfg);
            }
            if ui
                .add_enabled(
                    !rolling,
                    egui::Button::new("重置").min_size(vec2(72.0, 30.0)),
                )
                .on_hover_text("清空当前数据源的已抽取记录")
                .clicked()
            {
                self.reset(cfg, paths);
            }
        });
        ui.add_space(4.0);
        self.status(ui, cfg);
    }

    /// 状态行：候选/已抽取人数、提示与非法记录摘要。
    fn status(&self, ui: &mut Ui, cfg: &PickerConfig) {
        let candidates = self.candidate_count(cfg);
        let drawn = self.state.drawn_count(&cfg.source);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("候选 {candidates} 人 · 已抽取 {drawn} 人"))
                    .small()
                    .color(theme::TEXT_WEAK),
            );
            if let Some(error) = &self.load_error {
                ui.label(
                    RichText::new(error)
                        .small()
                        .color(ui.visuals().error_fg_color),
                );
            } else if !self.notice.is_empty() {
                ui.label(RichText::new(&self.notice).small().color(theme::TEXT_WEAK));
            }
        });

        let Some(warnings) = self.data.as_ref().map(|data| &data.warnings) else {
            return;
        };
        if warnings.is_empty() {
            return;
        }
        let warn_color = ui.visuals().warn_fg_color;
        for line in warnings.iter().take(3) {
            ui.label(RichText::new(line).small().color(warn_color));
        }
        if warnings.len() > 3 {
            ui.label(
                RichText::new(format!(
                    "另有 {} 条非法记录，详情见日志",
                    warnings.len() - 3
                ))
                .small()
                .color(warn_color),
            );
        }
    }

    /// 当前候选人数（按筛选与非重复记录计算）。
    fn candidate_count(&self, cfg: &PickerConfig) -> usize {
        let Some(data) = &self.data else {
            return 0;
        };
        let drawn: HashSet<i64> = self.state.drawn_ids(&cfg.source).iter().copied().collect();
        draw::candidates(&data.students, &cfg.filters, &drawn, cfg.allow_repeat).len()
    }

    /// 开始抽取：校验数据源与候选，进入滚动状态。
    fn start(&mut self, cfg: &PickerConfig) {
        let Some(data) = &self.data else {
            self.notice = self
                .load_error
                .clone()
                .unwrap_or_else(|| "请先选择数据源".to_string());
            return;
        };
        let slots = cfg.count.clamp(PICKER_COUNT_RANGE.0, PICKER_COUNT_RANGE.1) as usize;
        let drawn: HashSet<i64> = self.state.drawn_ids(&cfg.source).iter().copied().collect();
        let candidates: Vec<Student> =
            draw::candidates(&data.students, &cfg.filters, &drawn, cfg.allow_repeat)
                .into_iter()
                .cloned()
                .collect();
        if candidates.is_empty() {
            self.results.clear();
            self.results_source = None;
            self.rolling_names.clear();
            self.notice = if !cfg.allow_repeat && !drawn.is_empty() {
                "没有可抽取的候选：当前数据源已全部抽取，请重置".to_string()
            } else {
                "没有可抽取的候选：请检查分类筛选".to_string()
            };
            return;
        }

        let available = candidates.len();
        let deadline = if cfg.mode == "auto" {
            Some(Instant::now() + AUTO_STOP)
        } else {
            None
        };
        self.roll = Some(Roll {
            candidates,
            slots,
            deadline,
        });
        self.results.clear();
        self.results_source = None;
        self.rolling_names.clear();
        self.last_scroll = None;
        self.refresh_scroll();
        self.notice = if available < slots {
            format!("候选不足：候选 {available} 人，本次将抽取 {available} 人")
        } else {
            format!("抽取中：{slots} 人")
        };
    }

    /// 结束抽取：抽取最终结果并写入已抽取记录。
    fn finish(&mut self, cfg: &PickerConfig, paths: &Paths) {
        let Some(roll) = self.roll.take() else {
            return;
        };
        let pool: Vec<&Student> = roll.candidates.iter().collect();
        let planned = roll.slots.min(pool.len());
        let ids = draw::draw(&pool, planned, &mut self.rng);
        self.results = ids
            .iter()
            .filter_map(|id| {
                roll.candidates
                    .iter()
                    .find(|student| student.id == *id)
                    .map(|student| student.name.clone())
            })
            .collect();
        self.results_source = Some(cfg.source.clone());
        self.rolling_names.clear();
        self.last_scroll = None;

        let key = cfg.source.trim();
        if !key.is_empty() && !ids.is_empty() {
            self.state.add_drawn(key, &ids);
            if let Err(err) = self.state.save(paths) {
                log::warn!("保存班级抽取记录失败：{err}");
                self.notice = format!("抽取完成 {planned} 人，但保存记录失败：{err}");
                return;
            }
        }
        self.notice = if planned < roll.slots {
            format!("候选不足，仅抽取 {planned} 人")
        } else {
            format!("抽取完成：{planned} 人")
        };
    }

    /// 重置当前数据源的已抽取记录。
    fn reset(&mut self, cfg: &PickerConfig, paths: &Paths) {
        let key = cfg.source.trim();
        if key.is_empty() {
            self.notice = "请先选择数据源".to_string();
            return;
        }
        self.state.reset(key);
        self.roll = None;
        self.rolling_names.clear();
        self.results.clear();
        self.results_source = None;
        self.last_scroll = None;
        match self.state.save(paths) {
            Ok(()) => {
                log::info!("已重置班级抽取记录：{key}");
                self.notice = format!("已重置“{}”的抽取记录", display_name(&cfg.source));
            }
            Err(err) => {
                log::warn!("重置班级抽取记录失败：{err}");
                self.notice = format!("重置失败：{err}");
            }
        }
    }

    /// 设置页：导入名单到 `data\class`（重名自动追加序号）并设为当前数据源。
    fn import_source(&mut self, cfg: &mut PickerConfig, paths: &Paths) {
        let Some(picked) = rfd::FileDialog::new()
            .set_title("导入班级名单")
            .add_filter("班级名单（CSV / JSON）", &["csv", "json"])
            .pick_file()
        else {
            return;
        };
        match copy_into_data_dir(paths, &picked) {
            Ok(name) => {
                log::info!("已导入班级名单 {} → data\\class\\{name}", picked.display());
                cfg.source = name.clone();
                self.pending_source = Some(name.clone());
                self.loaded_for = None;
                self.sources = data::list_sources(paths);
                self.sources_loaded = true;
                self.settings_notice = Some(format!("已导入：{name}"));
            }
            Err(err) => {
                log::warn!("导入班级名单失败：{err}");
                self.settings_notice = Some(format!("导入失败：{err}"));
            }
        }
    }

    /// 设置页：清空指定数据源的已抽取记录。
    fn reset_state(&mut self, source: &str, paths: &Paths) {
        let key = source.trim();
        if key.is_empty() {
            self.settings_notice = Some("请先选择数据源".to_string());
            return;
        }
        self.state.reset(key);
        match self.state.save(paths) {
            Ok(()) => {
                log::info!("已清空班级抽取记录：{key}");
                self.loaded_for = None;
                self.roll = None;
                self.rolling_names.clear();
                self.results.clear();
                self.results_source = None;
                self.last_scroll = None;
                self.settings_notice = Some(format!("已清空“{}”的抽取记录", display_name(source)));
            }
            Err(err) => {
                log::warn!("清空班级抽取记录失败：{err}");
                self.settings_notice = Some(format!("清空失败：{err}"));
            }
        }
    }
}

/// 标题栏小按钮（无边框，悬停显示说明）。
fn title_button(ui: &mut Ui, text: &str, tooltip: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(text).color(theme::TEXT))
            .frame(false)
            .min_size(vec2(TITLE_BUTTON_SIZE[0], TITLE_BUTTON_SIZE[1])),
    )
    .on_hover_text(tooltip)
}

/// 主操作按钮（强调色填充）。
fn primary_button(ui: &mut Ui, text: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(text).color(Color32::WHITE))
            .fill(theme::ACCENT)
            .min_size(vec2(96.0, 30.0))
            .corner_radius(CornerRadius::same(8)),
    )
}

/// 单个结果槽位：圆角底 + 居中姓名。
fn slot(ui: &mut Ui, width: f32, text: &str, rolling: bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, SLOT_HEIGHT), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(8), theme::PANEL);
    painter.rect_stroke(
        rect,
        CornerRadius::same(8),
        Stroke::new(
            1.0_f32,
            if rolling {
                theme::ACCENT
            } else {
                theme::BORDER
            },
        ),
        StrokeKind::Inside,
    );
    let color = if text == "—" {
        theme::TEXT_DISABLED
    } else {
        theme::TEXT
    };
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        text,
        egui::FontId::proportional(15.0),
        color,
    );
}

/// 配置中的数据源显示名：外部绝对路径只显示文件名。
fn display_name(source: &str) -> String {
    Path::new(source)
        .file_name()
        .and_then(|name| name.to_str())
        .map(str::to_string)
        .unwrap_or_else(|| source.to_string())
}

/// 选择任意位置的名单文件。
fn pick_data_file() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title("选择班级名单")
        .add_filter("班级名单（CSV / JSON）", &["csv", "json"])
        .pick_file()
}

/// 复制名单到 `data\class`；重名时追加序号，返回最终文件名。
fn copy_into_data_dir(paths: &Paths, source: &Path) -> Result<String, String> {
    let extension = source
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if extension != "csv" && extension != "json" {
        return Err("仅支持 .csv / .json 文件".to_string());
    }
    let stem = source
        .file_stem()
        .and_then(|stem| stem.to_str())
        .map(str::trim)
        .filter(|stem| !stem.is_empty())
        .unwrap_or("名单");
    let dir = paths.data_sub("class");
    std::fs::create_dir_all(&dir)
        .map_err(|err| format!("创建目录 {} 失败：{err}", dir.display()))?;

    for index in 0..1000 {
        let name = if index == 0 {
            format!("{stem}.{extension}")
        } else {
            format!("{stem}({index}).{extension}")
        };
        let target = dir.join(&name);
        if target == source {
            // 文件已经位于数据目录，直接使用
            return Ok(name);
        }
        if target.exists() {
            continue;
        }
        std::fs::copy(source, &target)
            .map_err(|err| format!("复制到 {} 失败：{err}", target.display()))?;
        return Ok(name);
    }
    Err("同名文件过多，无法导入".to_string())
}

/// 用资源管理器打开目录（不存在时先创建）。
fn open_dir(dir: &Path) {
    if let Err(err) = std::fs::create_dir_all(dir) {
        log::warn!("创建目录 {} 失败：{err}", dir.display());
        return;
    }
    match std::process::Command::new("explorer").arg(dir).spawn() {
        Ok(_) => log::info!("已打开目录 {}", dir.display()),
        Err(err) => log::warn!("打开目录 {} 失败：{err}", dir.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_paths(name: &str) -> Paths {
        let root = std::env::temp_dir().join(format!(
            "classtools-picker-window-{}-{}",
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
        let mut tool = PickerTool::new();
        assert!(!tool.is_open(), "默认不打开窗口");

        tool.open();
        assert!(tool.is_open());
        tool.close();
        assert!(!tool.is_open());
    }

    #[test]
    fn closed_window_does_not_change_config() {
        let paths = temp_paths("closed");
        let mut tool = PickerTool::new();
        let mut cfg = PickerConfig::default();
        let ctx = Context::default();
        let mut changed = true;
        let _ = ctx.run(Default::default(), |ctx| {
            changed = tool.ui(ctx, &mut cfg, &paths);
        });
        assert!(!changed, "窗口未打开时不应改动配置");
        assert!(cfg.source.is_empty());
        assert!(tool.results.is_empty(), "未打开窗口不会产生结果");
    }

    /// 打开窗口并抽取一次，返回工具与配置。
    fn draw_once(paths: &Paths, name: &str) -> (PickerTool, PickerConfig) {
        std::fs::write(
            paths.data_sub("class").join(name),
            "id,name,组\n1,张三,1\n2,李四,3\n",
        )
        .expect("写入示例名单");

        let mut tool = PickerTool::new();
        tool.open();
        let mut cfg = PickerConfig::default();
        let ctx = Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            tool.ui(ctx, &mut cfg, paths);
        });
        tool.start(&cfg);
        tool.finish(&cfg, paths);
        (tool, cfg)
    }

    #[test]
    fn keep_result_keeps_results_after_reopen() {
        let paths = temp_paths("keep");
        let (mut tool, mut cfg) = draw_once(&paths, "名单.csv");
        assert_eq!(tool.results.len(), 1, "默认抽取 1 人");
        assert!(cfg.keep_result, "默认保留抽取结果");
        let kept = tool.results.clone();

        tool.close();
        assert_eq!(tool.results, kept, "保留开关打开时关闭不清空结果");

        tool.open();
        let ctx = Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            tool.ui(ctx, &mut cfg, &paths);
        });
        assert_eq!(tool.results, kept, "重新打开仍显示上次结果");
        assert_eq!(tool.state.drawn_count(&cfg.source), 1, "已抽取名单照常保留");
    }

    #[test]
    fn closing_without_keep_result_clears_results() {
        let paths = temp_paths("no-keep");
        let (mut tool, mut cfg) = draw_once(&paths, "名单.csv");
        assert_eq!(tool.results.len(), 1);

        cfg.keep_result = false;
        let ctx = Context::default();
        // 先绘制一帧，让工具同步“保留抽取结果”开关
        let _ = ctx.run(Default::default(), |ctx| {
            tool.ui(ctx, &mut cfg, &paths);
        });
        tool.close();
        assert!(tool.results.is_empty(), "关闭后清空结果框");
        assert_eq!(
            tool.state.drawn_count(&cfg.source),
            1,
            "已抽取名单不受影响，只有重置才清空"
        );

        tool.open();
        let _ = ctx.run(Default::default(), |ctx| {
            tool.ui(ctx, &mut cfg, &paths);
        });
        assert!(tool.results.is_empty(), "重新打开结果框为空");
    }

    #[test]
    fn closing_while_rolling_stops_and_respects_keep_result() {
        let paths = temp_paths("rolling");
        std::fs::write(
            paths.data_sub("class").join("名单.csv"),
            "id,name\n1,张三\n2,李四\n3,王五\n",
        )
        .expect("写入示例名单");

        let mut tool = PickerTool::new();
        tool.open();
        let mut cfg = PickerConfig::default();
        let ctx = Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            tool.ui(ctx, &mut cfg, &paths);
        });
        tool.start(&cfg);
        assert!(tool.roll.is_some(), "开始抽取后进入滚动状态");

        tool.close();
        assert!(tool.roll.is_none(), "关闭窗口应停止滚动");
        assert!(tool.rolling_names.is_empty());
        assert_eq!(tool.last_scroll, None, "不应残留滚动计时状态");
        assert!(tool.results.is_empty(), "滚动中未产生最终结果");
    }

    #[test]
    fn open_window_loads_first_source_and_draws_panel() {
        let paths = temp_paths("draw");
        std::fs::write(
            paths.data_sub("class").join("名单.csv"),
            "id,name,组\n1,张三,1\n2,李四,3\n",
        )
        .expect("写入示例名单");

        let mut tool = PickerTool::new();
        tool.open();
        let mut cfg = PickerConfig::default();
        let ctx = Context::default();
        let mut changed = false;
        let _ = ctx.run(Default::default(), |ctx| {
            changed = tool.ui(ctx, &mut cfg, &paths);
        });

        assert!(changed, "首次打开应自动选中数据源并请求保存");
        assert_eq!(cfg.source, "名单.csv");
        assert_eq!(
            tool.data.as_ref().map(|data| data.students.len()),
            Some(2),
            "名单应已解析"
        );
    }
}
