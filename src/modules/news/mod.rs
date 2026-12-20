//! 网络小新闻模块：60s API 数据、离线缓存与新闻窗口。
//!
//! 职责：
//! 1. 读取 `modules.news` 配置，写回时保留管理器维护的 `enabled`；
//! 2. 在后台线程请求 60s API（单次超时 10 秒、失败重试一次），界面线程只轮询结果；
//! 3. 成功时写入 `temp\news\last.json`；失败时保留缓存并在窗口标注“离线缓存”；
//! 4. 显示方式（`display_mode`）：
//!    - `window` 独立窗口（[`window`] 的 `news.main`）：由管理器“打开新闻窗口”手动打开；
//!    - `mini` 左上角小窗（`news.mini`）：模块启用即自动显示，每 `rotate_sec` 秒
//!      重新随机取过去一年（不含今天）中某一天的新闻，请求在途时跳过本轮；
//! 5. 关闭窗口只隐藏视口，模块继续运行，可随时从管理器再次打开。

mod api;
mod cache;
mod config;
mod recall;
mod window;

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use chrono::{DateTime, Local};
use egui::{RichText, Ui};

use crate::core::module::{Module, ModuleCtx, module_enabled};
use crate::core::theme;
use crate::ui::widgets;

use api::NewsData;
use cache::CacheEntry;
use config::{ANCHORS, DISPLAY_MODES, MINI_OFFSET_RANGE, NewsConfig, ROTATE_SEC_RANGE};
use recall::DateCache;
use window::{MiniView, NewsMiniWindow, NewsView, NewsWindow, WindowAction};

/// 模块 id，同时是配置键 `modules.news`。
const MODULE_ID: &str = "news";
/// 打开窗口时，距上次成功获取超过该时长就后台刷新。
const REFRESH_INTERVAL: Duration = Duration::from_secs(600);
/// 小窗可见时的重绘间隔（刷新“N 秒后切换”计数）。
const MINI_REPAINT: Duration = Duration::from_millis(500);

/// 当前实际生效的显示方式。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum DisplayMode {
    /// 独立窗口（手动打开）。
    #[default]
    Window,
    /// 左上角小窗（自动显示 + 随机回顾）。
    Mini,
}

/// 在途请求。
struct Request {
    /// 结果接收端。
    rx: Receiver<Result<NewsData, String>>,
    /// 随机回顾请求的日期；`None` 表示“获取最新”。
    date: Option<String>,
}

/// 小窗轮换状态。
#[derive(Default)]
struct MiniRotation {
    /// 下次切换时刻。
    due: Option<Instant>,
    /// 上一轮选中的日期（避免连续两轮相同）。
    last: Option<String>,
}

/// 网络小新闻模块。
#[derive(Default)]
pub struct NewsModule {
    /// 当前生效配置。
    cfg: NewsConfig,
    /// 当前展示的数据（来自网络或缓存）。
    data: Option<NewsData>,
    /// 当前数据是否来自离线缓存。
    from_cache: bool,
    /// 数据获取时刻（本地时间）。
    updated: Option<DateTime<Local>>,
    /// 是否正在获取。
    loading: bool,
    /// 最近一次失败原因。
    error: Option<String>,
    /// 在途请求；`None` 表示没有请求在途。
    request: Option<Request>,
    /// 本次运行内最近一次成功获取“最新新闻”的时刻。
    last_success: Option<Instant>,
    /// 窗口是否可见（关闭只隐藏视口，不停止模块）。
    visible: bool,
    /// 已应用的显示方式（与配置不一致时切换）。
    mode: DisplayMode,
    /// 独立新闻窗口。
    window: NewsWindow,
    /// 左上角新闻小窗。
    mini_window: NewsMiniWindow,
    /// 随机回顾已获取日期的内存缓存（不写盘）。
    dates: DateCache,
    /// 随机回顾使用的随机数生成器。
    rng: recall::Rng,
    /// 小窗轮换状态。
    mini: MiniRotation,
    /// 模块是否已启动。
    running: bool,
    /// 设置页操作提示（文本, 是否为错误）。
    notice: Option<(String, bool)>,
}

impl NewsModule {
    /// 缓存目录 `temp\news`。
    fn cache_dir(ctx: &ModuleCtx) -> PathBuf {
        ctx.paths().temp_sub("news")
    }

    /// 从缓存恢复数据（不计入“本次运行是否成功获取”）。
    fn load_cache(&mut self, ctx: &ModuleCtx) {
        let Some(entry) = cache::load(&Self::cache_dir(ctx)) else {
            return;
        };
        self.updated = entry.fetched_local();
        self.data = Some(entry.data);
        self.from_cache = true;
        match self.updated {
            Some(time) => log::info!("已载入新闻缓存（{}）", time.format("%Y-%m-%d %H:%M")),
            None => log::info!("已载入新闻缓存（时间未知）"),
        }
    }

    /// 无数据时先载入缓存，避免窗口空白。
    fn load_cache_if_empty(&mut self, ctx: &ModuleCtx) {
        if self.data.is_none() {
            self.load_cache(ctx);
        }
    }

    /// 启动后台请求；已有请求在途时忽略。
    fn start_fetch(&mut self, ctx: &ModuleCtx) {
        self.start_request(ctx, None);
    }

    /// 启动后台请求：`date` 为随机回顾的日期，`None` 表示获取最新新闻。
    fn start_request(&mut self, ctx: &ModuleCtx, date: Option<String>) {
        if self.request.is_some() {
            return;
        }
        let http = ctx.http().clone();
        let (tx, rx) = mpsc::channel();
        let target = date.clone();
        let spawned = std::thread::Builder::new()
            .name("news-fetch".to_string())
            .spawn(move || {
                let result = match &target {
                    Some(date) => api::fetch_date(&http, date),
                    None => api::fetch(&http, api::ENDPOINT),
                };
                // 接收端被丢弃（模块停止）时发送会失败，线程随之结束
                let _ = tx.send(result);
            });
        match spawned {
            Ok(_) => {
                match &date {
                    Some(target) => log::info!("开始获取 {target} 的网络小新闻"),
                    None => log::info!("开始获取网络小新闻"),
                }
                self.request = Some(Request { rx, date });
                self.loading = true;
                self.error = None;
                ctx.egui_ctx.request_repaint();
            }
            Err(err) => {
                self.loading = false;
                self.error = Some("无法启动网络请求，请稍后重试".to_string());
                log::warn!("创建新闻请求线程失败：{err}");
            }
        }
    }

    /// 轮询后台请求结果：成功写缓存并更新界面，失败保留现有数据。
    fn poll(&mut self, ctx: &ModuleCtx) {
        let Some(request) = self.request.take() else {
            return;
        };
        match request.rx.try_recv() {
            Ok(Ok(data)) => {
                self.loading = false;
                self.error = None;
                self.from_cache = false;
                self.updated = Some(ctx.now);

                match &request.date {
                    Some(date) => {
                        // 随机回顾：只进内存缓存，不写盘，避免每次轮换都落盘
                        log::info!("随机回顾已更新：{date}（{} 条）", data.news.len());
                        self.dates.insert(date.clone(), data.clone());
                        log::debug!("随机回顾内存缓存：{} 天", self.dates.len());
                    }
                    None => {
                        self.last_success = Some(Instant::now());
                        log::info!("网络小新闻已更新：{} 条（{}）", data.news.len(), data.date);
                        log::debug!("新闻接口数据更新时间：{}", data.api_updated);
                        let entry = CacheEntry {
                            fetched_at: ctx.now.to_rfc3339(),
                            data: data.clone(),
                        };
                        if let Err(err) = cache::save(&Self::cache_dir(ctx), &entry) {
                            log::warn!("写入新闻缓存失败：{err}");
                        }
                    }
                }
                self.data = Some(data);
            }
            Ok(Err(err)) => {
                self.loading = false;
                log::warn!("获取网络小新闻失败：{err}");
                self.error = Some(err);
                // 失败时保留最近一次成功的缓存内容，并在窗口标注“离线缓存”
                if self.data.is_none() {
                    self.load_cache(ctx);
                } else {
                    self.from_cache = true;
                }
            }
            Err(TryRecvError::Empty) => self.request = Some(request),
            Err(TryRecvError::Disconnected) => {
                self.loading = false;
                self.error = Some("请求线程意外结束，请重试".to_string());
                log::warn!("新闻请求线程意外结束");
            }
        }
        ctx.egui_ctx.request_repaint();
    }

    /// 与管理器保持启用状态一致；不一致时写回配置（不会覆盖管理器的开关）。
    fn sync_enabled(&mut self, ctx: &mut ModuleCtx) {
        let enabled = module_enabled(ctx.config, MODULE_ID);
        if self.cfg.enabled != enabled {
            self.cfg.enabled = enabled;
            ctx.save_module_config(MODULE_ID, &self.cfg);
        }
    }

    /// 同步配置文件中的显示方式、位置与间隔（外部改动也会生效）。
    fn sync_config(&mut self, ctx: &mut ModuleCtx) {
        let stored: NewsConfig = ctx.module_config(MODULE_ID);
        let mut cfg = stored.normalized();
        cfg.enabled = module_enabled(ctx.config, MODULE_ID);
        if cfg == self.cfg {
            return;
        }
        let rotate_changed = cfg.rotate_sec != self.cfg.rotate_sec;
        self.cfg = cfg;
        if rotate_changed && self.mode == DisplayMode::Mini {
            self.mini.due = Some(Instant::now() + self.rotate_interval());
        }
    }

    /// 按配置切换显示方式：小窗自动显示，独立窗口保持手动打开。
    fn sync_mode(&mut self, ctx: &mut ModuleCtx) {
        if !self.running {
            return;
        }
        let target = if self.cfg.is_mini() {
            DisplayMode::Mini
        } else {
            DisplayMode::Window
        };
        if target == self.mode {
            return;
        }
        let previous = std::mem::replace(&mut self.mode, target);
        match target {
            DisplayMode::Mini => {
                // 小窗不依赖管理器手动打开：切换后立即显示并开始随机回顾
                self.window.reset();
                self.visible = true;
                self.load_cache_if_empty(ctx);
                self.mini = MiniRotation {
                    due: Some(Instant::now()),
                    last: None,
                };
                log::info!(
                    "新闻显示方式切换为小窗：自动显示，每 {} 秒随机回顾历史新闻",
                    self.cfg.rotate_sec
                );
            }
            DisplayMode::Window => {
                self.mini_window.reset();
                self.mini.due = None;
                if previous == DisplayMode::Mini {
                    // 切回独立窗口时不自动打开大窗，保持“手动打开”的语义
                    self.visible = false;
                }
                log::info!("新闻显示方式切换为独立窗口：窗口需手动打开");
            }
        }
        ctx.egui_ctx.request_repaint();
    }

    /// 小窗切换间隔。
    fn rotate_interval(&self) -> Duration {
        let seconds = self
            .cfg
            .rotate_sec
            .clamp(ROTATE_SEC_RANGE.0, ROTATE_SEC_RANGE.1);
        Duration::from_secs(seconds as u64)
    }

    /// 距下次切换的秒数（向上取整，0 表示即将切换）。
    fn seconds_to_rotate(&self) -> i32 {
        let Some(due) = self.mini.due else {
            return 0;
        };
        let millis = due.saturating_duration_since(Instant::now()).as_millis();
        millis.div_ceil(1000).min(600) as i32
    }

    /// 到达间隔后随机取一天；请求在途时跳过本轮。
    fn rotate_if_due(&mut self, ctx: &mut ModuleCtx) {
        let now = Instant::now();
        let Some(due) = self.mini.due else {
            self.mini.due = Some(now + self.rotate_interval());
            return;
        };
        if now < due {
            return;
        }
        // 先排下一轮：本轮即使被跳过也不会忙等
        self.mini.due = Some(now + self.rotate_interval());
        if self.request.is_some() {
            log::debug!("随机回顾：上一轮请求仍在进行，跳过本轮");
            return;
        }

        let date = recall::random_date(
            ctx.now.date_naive(),
            self.mini.last.as_deref(),
            &mut self.rng,
        );
        self.mini.last = Some(date.clone());
        if let Some(data) = self.dates.get(&date).cloned() {
            self.data = Some(data);
            self.from_cache = false;
            self.error = None;
            self.updated = Some(ctx.now);
            log::debug!("随机回顾命中内存缓存：{date}");
            ctx.egui_ctx.request_repaint();
            return;
        }
        self.start_request(ctx, Some(date));
    }

    /// 独立窗口的一帧。
    fn tick_window(&mut self, ctx: &mut ModuleCtx) {
        let view = NewsView {
            loading: self.loading,
            data: self.data.as_ref(),
            from_cache: self.from_cache,
            updated: self.updated,
            error: self.error.as_deref(),
        };
        match self.window.show(&ctx.egui_ctx, &view) {
            WindowAction::Close => {
                self.visible = false;
                self.window.reset();
                log::info!("新闻窗口已关闭");
                ctx.egui_ctx.request_repaint();
            }
            WindowAction::Refresh => self.start_fetch(ctx),
            WindowAction::None => {}
        }

        // 加载中持续重绘，保证结果返回后界面及时更新
        if self.loading {
            ctx.egui_ctx.request_repaint();
        }
    }

    /// 小窗的一帧。
    fn tick_mini(&mut self, ctx: &mut ModuleCtx) {
        self.rotate_if_due(ctx);
        let view = MiniView {
            loading: self.loading,
            data: self.data.as_ref(),
            error: self.error.as_deref(),
            next_rotate_in: self.seconds_to_rotate(),
        };
        match self.mini_window.show(&ctx.egui_ctx, &view, &self.cfg) {
            WindowAction::Close => {
                self.visible = false;
                self.mini_window.reset();
                log::info!("新闻小窗已关闭（模块继续运行）");
                ctx.egui_ctx.request_repaint();
            }
            WindowAction::Refresh => {
                self.mini.due = Some(Instant::now());
                self.rotate_if_due(ctx);
            }
            WindowAction::None => {}
        }

        // 小窗需要持续刷新“N 秒后切换”计数
        if self.loading {
            ctx.egui_ctx.request_repaint();
        } else {
            ctx.egui_ctx.request_repaint_after(MINI_REPAINT);
        }
    }
}

impl Module for NewsModule {
    fn id(&self) -> &'static str {
        MODULE_ID
    }

    fn name(&self) -> &'static str {
        "网络小新闻"
    }

    fn description(&self) -> &'static str {
        "60s 每日新闻"
    }

    /// 新闻窗口通过“打开窗口”按钮显示（小窗模式下自动显示）。
    fn has_window(&self) -> bool {
        true
    }

    fn start(&mut self, ctx: &mut ModuleCtx) {
        let stored: NewsConfig = ctx.module_config(MODULE_ID);
        let mut cfg = stored.normalized();
        cfg.enabled = module_enabled(ctx.config, MODULE_ID);
        if cfg != stored {
            ctx.save_module_config(MODULE_ID, &cfg);
        }

        self.cfg = cfg;
        self.data = None;
        self.from_cache = false;
        self.updated = None;
        self.loading = false;
        self.error = None;
        self.request = None;
        self.last_success = None;
        self.notice = None;
        self.visible = false;
        self.mode = DisplayMode::Window;
        self.window.reset();
        self.mini_window.reset();
        self.dates.clear();
        self.mini = MiniRotation::default();
        self.running = true;
        // 小窗模式启用即自动显示
        self.sync_mode(ctx);
        log::info!(
            "网络小新闻模块已启动（显示方式：{}）",
            if self.cfg.is_mini() {
                "小窗"
            } else {
                "独立窗口"
            }
        );
    }

    fn stop(&mut self, ctx: &mut ModuleCtx) {
        self.running = false;
        self.visible = false;
        self.loading = false;
        // 丢弃接收端，后台线程在发送时自然结束；缓存文件保留
        self.request = None;
        self.window.reset();
        self.mini_window.reset();
        self.mini = MiniRotation::default();
        self.mode = DisplayMode::Window;
        self.dates.clear();
        log::info!("网络小新闻模块已停止");
        ctx.egui_ctx.request_repaint();
    }

    fn open_window(&mut self, ctx: &mut ModuleCtx) {
        self.visible = true;
        // 先展示缓存，避免首次打开白屏
        self.load_cache_if_empty(ctx);

        // 未启用时模块不参与每帧驱动，窗口无法绘制，这里不发起无效请求
        if !self.running {
            log::info!("网络小新闻模块未启用，新闻窗口将在启用后显示");
            ctx.egui_ctx.request_repaint();
            return;
        }

        match self.mode {
            // 小窗：立即随机取一天（请求在途时由轮换逻辑跳过）
            DisplayMode::Mini => self.mini.due = Some(Instant::now()),
            DisplayMode::Window => {
                let stale = self
                    .last_success
                    .is_none_or(|time| time.elapsed() >= REFRESH_INTERVAL);
                if stale {
                    self.start_fetch(ctx);
                } else {
                    log::debug!("新闻数据仍新鲜，跳过本次刷新");
                }
            }
        }
        ctx.egui_ctx.request_repaint();
    }

    fn tick(&mut self, ctx: &mut ModuleCtx) {
        if !self.running {
            return;
        }
        self.sync_enabled(ctx);
        self.sync_config(ctx);
        self.sync_mode(ctx);
        self.poll(ctx);

        if !self.visible {
            return;
        }

        match self.mode {
            DisplayMode::Mini => self.tick_mini(ctx),
            DisplayMode::Window => self.tick_window(ctx),
        }
    }

    fn settings_ui(&mut self, ui: &mut Ui, ctx: &mut ModuleCtx) {
        // 模块未启用时以配置文件为准，避免用默认值覆盖已保存的配置
        if !self.running {
            self.cfg = ctx.module_config::<NewsConfig>(MODULE_ID).normalized();
        }
        self.sync_enabled(ctx);

        ui.label(
            RichText::new("数据来源：60s API（https://60s.viki.moe/v2/60s），每天更新一次；网络失败时展示最近一次成功获取的离线缓存。")
                .small()
                .color(theme::TEXT_WEAK),
        );
        ui.add_space(8.0);

        let mut cfg = self.cfg.clone();
        if display_settings_ui(ui, &mut cfg) {
            self.cfg = cfg.normalized();
            self.cfg.enabled = module_enabled(ctx.config, MODULE_ID);
            ctx.save_module_config(MODULE_ID, &self.cfg);
            // 显示方式可能刚被修改：立即生效（小窗自动显示 / 独立窗口收起）
            self.sync_mode(ctx);
            ctx.egui_ctx.request_repaint();
        }

        ui.add_space(8.0);
        let open_label = if self.cfg.is_mini() {
            "打开小窗"
        } else {
            "打开新闻窗口"
        };
        if ui.button(open_label).clicked() {
            if self.running {
                self.open_window(ctx);
                self.notice = Some(("已请求打开新闻窗口".to_string(), false));
            } else {
                self.notice = Some(("模块未启用，启用后才会显示新闻窗口".to_string(), true));
            }
        }

        ui.add_space(8.0);
        let dir = Self::cache_dir(ctx);
        let cached = cache::load(&dir);
        match &cached {
            Some(entry) => {
                let time = entry
                    .fetched_local()
                    .map(|time| time.format("%Y-%m-%d %H:%M").to_string())
                    .unwrap_or_else(|| entry.fetched_at.clone());
                let size = cache::file_size(&dir).unwrap_or(0);
                ui.label(
                    RichText::new(format!(
                        "缓存：{time}，{} 条新闻，{}",
                        entry.data.news.len(),
                        format_size(size)
                    ))
                    .small()
                    .color(theme::TEXT_WEAK),
                );
            }
            None => {
                ui.label(RichText::new("缓存：暂无").small().color(theme::TEXT_WEAK));
            }
        }

        if ui.button("清空缓存").clicked() {
            match cache::clear(&dir) {
                Ok(()) => {
                    // 当前展示的是缓存内容时同步回到无缓存状态
                    if self.from_cache {
                        self.data = None;
                        self.updated = None;
                        self.from_cache = false;
                        self.error = None;
                    }
                    self.dates.clear();
                    self.notice = Some(("缓存已清空".to_string(), false));
                    log::info!("新闻缓存已清空");
                    ctx.egui_ctx.request_repaint();
                }
                Err(err) => {
                    self.notice = Some((format!("清空缓存失败：{err}"), true));
                    log::warn!("清空新闻缓存失败：{err}");
                }
            }
        }

        if let Some((text, error)) = &self.notice {
            let color = if *error {
                ui.visuals().error_fg_color
            } else {
                theme::TEXT_WEAK
            };
            ui.label(RichText::new(text).small().color(color));
        }
    }
}

/// 显示方式与小窗配置控件；返回配置是否有变化。
fn display_settings_ui(ui: &mut Ui, cfg: &mut NewsConfig) -> bool {
    let before = cfg.clone();

    widgets::labeled_row(
        ui,
        "显示方式",
        "小窗模式启用后自动显示，并随机回顾历史新闻",
        |ui| {
            let labels: Vec<&str> = DISPLAY_MODES.iter().map(|(_, label)| *label).collect();
            let mut index = DISPLAY_MODES
                .iter()
                .position(|(key, _)| *key == cfg.display_mode)
                .unwrap_or(0);
            if widgets::chip_dropdown(ui, "news.display_mode", &mut index, &labels) {
                cfg.display_mode = DISPLAY_MODES[index].0.to_string();
            }
        },
    );

    if cfg.is_mini() {
        widgets::labeled_row(
            ui,
            "小窗锚点",
            "九宫格位置 + 偏移（逻辑像素）",
            |ui| {
                let labels: Vec<&str> = ANCHORS.iter().map(|(_, label)| *label).collect();
                let mut index = ANCHORS
                    .iter()
                    .position(|(key, _)| *key == cfg.mini_anchor)
                    .unwrap_or(0);
                if widgets::chip_dropdown(ui, "news.mini_anchor", &mut index, &labels) {
                    cfg.mini_anchor = ANCHORS[index].0.to_string();
                }
                ui.label("偏移 X");
                widgets::number_field(
                    ui,
                    "news.mini_offset_x",
                    &mut cfg.mini_offset_x,
                    MINI_OFFSET_RANGE.0,
                    MINI_OFFSET_RANGE.1,
                    1,
                );
                ui.label("偏移 Y");
                widgets::number_field(
                    ui,
                    "news.mini_offset_y",
                    &mut cfg.mini_offset_y,
                    MINI_OFFSET_RANGE.0,
                    MINI_OFFSET_RANGE.1,
                    1,
                );
            },
        );

        widgets::labeled_row(
            ui,
            "切换间隔",
            "5 – 600 秒；每轮随机取过去一年中的一天",
            |ui| {
                widgets::number_field(
                    ui,
                    "news.rotate_sec",
                    &mut cfg.rotate_sec,
                    ROTATE_SEC_RANGE.0,
                    ROTATE_SEC_RANGE.1,
                    1,
                );
                ui.label("秒");
            },
        );
    }

    *cfg != before
}

/// 文件大小的可读文本。
fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    let value = bytes as f64;
    if value < KB {
        format!("{bytes} B")
    } else if value < MB {
        format!("{:.1} KB", value / KB)
    } else {
        format!("{:.1} MB", value / MB)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_metadata_is_stable() {
        let module = NewsModule::default();
        assert_eq!(module.id(), "news");
        assert_eq!(module.name(), "网络小新闻");
        assert_eq!(module.description(), "60s 每日新闻");
        assert!(module.has_window(), "新闻窗口通过按钮打开");
        assert!(module.named_fonts().is_empty(), "使用默认字体");
    }

    #[test]
    fn default_state_is_hidden_and_idle() {
        let module = NewsModule::default();
        assert!(!module.running);
        assert!(!module.visible);
        assert!(!module.loading);
        assert!(module.data.is_none());
        assert!(module.request.is_none());
        assert!(!module.cfg.enabled);
        assert_eq!(module.mode, DisplayMode::Window, "默认独立窗口");
    }

    #[test]
    fn rotate_interval_clamps_to_range() {
        let mut module = NewsModule::default();
        module.cfg.rotate_sec = 1;
        assert_eq!(module.rotate_interval(), Duration::from_secs(5));
        module.cfg.rotate_sec = 10_000;
        assert_eq!(module.rotate_interval(), Duration::from_secs(600));
        module.cfg.rotate_sec = 30;
        assert_eq!(module.rotate_interval(), Duration::from_secs(30));
    }

    #[test]
    fn seconds_to_rotate_counts_down_and_zeroes_without_deadline() {
        let mut module = NewsModule::default();
        assert_eq!(module.seconds_to_rotate(), 0, "未排期时显示 0");
        module.mini.due = Some(Instant::now() + Duration::from_secs(9));
        let seconds = module.seconds_to_rotate();
        assert!((8..=9).contains(&seconds), "{seconds}");
    }

    #[test]
    fn format_size_uses_readable_units() {
        assert_eq!(format_size(0), "0 B");
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(2048), "2.0 KB");
        assert_eq!(format_size(3 * 1024 * 1024), "3.0 MB");
    }

    /// 渲染一次显示方式设置区，返回配置是否被改动。
    fn render_display_settings(cfg: &mut NewsConfig) -> bool {
        let ctx = egui::Context::default();
        let mut changed = true;
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                changed = display_settings_ui(ui, cfg);
            });
        });
        changed
    }

    #[test]
    fn display_settings_render_for_window_and_mini_modes() {
        let mut cfg = NewsConfig::default();
        assert!(!render_display_settings(&mut cfg), "仅绘制不应改动配置");
        assert_eq!(cfg.display_mode, "window", "独立窗口模式不显示小窗选项");

        let mut cfg = NewsConfig {
            display_mode: "mini".to_string(),
            ..NewsConfig::default()
        };
        assert!(!render_display_settings(&mut cfg));
        assert_eq!(cfg.mini_anchor, "top-left");
        assert_eq!(cfg.rotate_sec, 15);
    }
}
