//! 网络小新闻模块：60s API 数据、离线缓存与桌面小窗。
//!
//! 职责：
//! 1. 读取 `modules.news` 配置，写回时保留管理器维护的 `enabled`；
//! 2. 启用后以桌面小窗常驻显示（[`window`] 的 `news.mini`），停用即隐藏；
//! 3. 每 `rotate_sec` 秒随机取过去一年（不含今天）中某一天的新闻，在后台线程请求
//!    60s API（单次超时 10 秒、失败重试一次），界面线程只轮询结果；请求在途时跳过本轮；
//! 4. 成功的数据进内存缓存（[`recall::DateCache`]，30 天），并按需写回
//!    `temp\news\last.json` 离线缓存；失败保留当前内容并提示；
//! 5. 启动/启用时先加载离线缓存，再触发随机回顾；内容超出小窗高度时由窗口自动滚动。

mod api;
mod cache;
mod config;
mod recall;
mod window;

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use egui::{RichText, Ui};

use crate::core::module::{Module, ModuleCtx, module_enabled};
use crate::core::theme;
use crate::ui::widgets;

use api::NewsData;
use cache::CacheEntry;
use config::{
    ANCHORS, FONT_SIZE_RANGE, HEIGHT_RANGE, NewsConfig, OFFSET_RANGE, ROTATE_SEC_RANGE,
    SCROLL_SEC_RANGE, WIDTH_RANGE,
};
use recall::DateCache;
use window::{MiniView, NewsMiniWindow, WindowAction};

/// 模块 id，同时是配置键 `modules.news`。
const MODULE_ID: &str = "news";
/// 小窗可见时的重绘间隔（刷新“N 秒后切换”倒计时与滚动计时）。
const WINDOW_REPAINT: Duration = Duration::from_millis(250);
/// 后台请求在途时的重绘间隔（及时轮询结果）。
const LOADING_REPAINT: Duration = Duration::from_millis(100);
/// 随机回顾结果写回离线缓存的最小间隔：避免每轮切换都写盘。
const CACHE_WRITE_INTERVAL: Duration = Duration::from_secs(600);

/// 在途请求。
struct Request {
    /// 结果接收端。
    rx: Receiver<Result<NewsData, String>>,
    /// 随机回顾请求的日期（`YYYY-MM-DD`）。
    date: String,
}

/// 随机回顾轮换状态。
#[derive(Default)]
struct Rotation {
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
    /// 当前展示的数据（来自网络或离线缓存）。
    data: Option<NewsData>,
    /// 当前数据是否来自启动时载入的离线缓存。
    from_cache: bool,
    /// 是否正在获取。
    loading: bool,
    /// 最近一次失败原因。
    error: Option<String>,
    /// 在途请求；`None` 表示没有请求在途。
    request: Option<Request>,
    /// 桌面小窗。
    mini_window: NewsMiniWindow,
    /// 随机回顾已获取日期的内存缓存（不写盘）。
    dates: DateCache,
    /// 随机回顾使用的随机数生成器。
    rng: recall::Rng,
    /// 随机回顾轮换状态。
    rotation: Rotation,
    /// 模块是否已启动。
    running: bool,
    /// 设置页操作提示（文本, 是否为错误）。
    notice: Option<(String, bool)>,
    /// 本次运行最近一次写回离线缓存的时刻。
    last_persist: Option<Instant>,
    /// 最近一次写回离线缓存的日期。
    persisted_date: Option<String>,
}

impl NewsModule {
    /// 缓存目录 `temp\news`。
    fn cache_dir(ctx: &ModuleCtx) -> PathBuf {
        ctx.paths().temp_sub("news")
    }

    /// 从离线缓存恢复数据（启动时先展示，避免窗口空白）。
    fn load_cache(&mut self, ctx: &ModuleCtx) {
        let Some(entry) = cache::load(&Self::cache_dir(ctx)) else {
            return;
        };
        let fetched = entry.fetched_local();
        self.data = Some(entry.data);
        self.from_cache = true;
        match fetched {
            Some(time) => log::info!("已载入新闻缓存（{}）", time.format("%Y-%m-%d %H:%M")),
            None => log::info!("已载入新闻缓存（时间未知）"),
        }
    }

    /// 启动后台请求；已有请求在途时忽略。
    fn start_request(&mut self, ctx: &ModuleCtx, date: String) {
        if self.request.is_some() {
            return;
        }
        let http = ctx.http().clone();
        let (tx, rx) = mpsc::channel();
        let target = date.clone();
        let spawned = std::thread::Builder::new()
            .name("news-fetch".to_string())
            .spawn(move || {
                let result = api::fetch_date(&http, &target);
                // 接收端被丢弃（模块停止）时发送会失败，线程随之结束
                let _ = tx.send(result);
            });
        match spawned {
            Ok(_) => {
                log::info!("开始获取 {date} 的网络小新闻");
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

    /// 随机回顾成功后是否把这次数据写回 `last.json`。
    ///
    /// 随机回顾每 `rotate_sec` 秒换一天，逐次写盘过于频繁，因此：
    /// - 当天新闻总是写回（离线缓存优先保存最新内容）；
    /// - 本次运行首次成功时写回一份，保证下次启动有离线缓存；
    /// - 其余情况至少间隔 [`CACHE_WRITE_INTERVAL`] 且日期变化后才写回。
    fn should_persist(&self, date: &str, today: &str) -> bool {
        if date == today {
            return true;
        }
        match self.last_persist {
            None => true,
            Some(time) => {
                time.elapsed() >= CACHE_WRITE_INTERVAL
                    && self.persisted_date.as_deref() != Some(date)
            }
        }
    }

    /// 写回离线缓存 `temp\news\last.json`，并记录本次写盘时刻与日期。
    fn write_cache(&mut self, ctx: &ModuleCtx, date: &str, data: &NewsData) {
        let entry = CacheEntry {
            fetched_at: ctx.now.to_rfc3339(),
            data: data.clone(),
        };
        match cache::save(&Self::cache_dir(ctx), &entry) {
            Ok(()) => {
                self.last_persist = Some(Instant::now());
                self.persisted_date = Some(date.to_string());
                log::debug!("随机回顾结果已写回离线缓存：{date}");
            }
            Err(err) => log::warn!("写入新闻缓存失败：{err}"),
        }
    }

    /// 轮询后台请求结果：成功更新界面并缓存，失败保留现有数据。
    fn poll(&mut self, ctx: &ModuleCtx) {
        let Some(request) = self.request.take() else {
            return;
        };
        match request.rx.try_recv() {
            Ok(Ok(data)) => {
                self.loading = false;
                self.error = None;
                self.from_cache = false;
                let date = request.date;
                log::info!("随机回顾已更新：{date}（{} 条）", data.news.len());
                self.dates.insert(date.clone(), data.clone());
                log::debug!("随机回顾内存缓存：{} 天", self.dates.len());

                let today = ctx.now.date_naive().format("%Y-%m-%d").to_string();
                if self.should_persist(&date, &today) {
                    self.write_cache(ctx, &date, &data);
                }
                self.data = Some(data);
                ctx.egui_ctx.request_repaint();
            }
            Ok(Err(err)) => {
                self.loading = false;
                log::warn!("随机回顾获取新闻失败：{err}");
                self.error = Some(err);
                // 失败时保留当前内容，只在状态行提示错误
                ctx.egui_ctx.request_repaint();
            }
            Err(TryRecvError::Empty) => self.request = Some(request),
            Err(TryRecvError::Disconnected) => {
                self.loading = false;
                self.error = Some("请求线程意外结束，请重试".to_string());
                log::warn!("新闻请求线程意外结束");
                ctx.egui_ctx.request_repaint();
            }
        }
    }

    /// 与管理器保持启用状态一致；不一致时写回配置（不会覆盖管理器的开关）。
    fn sync_enabled(&mut self, ctx: &mut ModuleCtx) {
        let enabled = module_enabled(ctx.config, MODULE_ID);
        if self.cfg.enabled != enabled {
            self.cfg.enabled = enabled;
            ctx.save_module_config(MODULE_ID, &self.cfg);
        }
    }

    /// 同步配置文件中的位置、尺寸、外观与间隔（外部改动也会生效）。
    fn sync_config(&mut self, ctx: &mut ModuleCtx) {
        let stored: NewsConfig = ctx.module_config(MODULE_ID);
        let mut cfg = stored.normalized();
        cfg.enabled = module_enabled(ctx.config, MODULE_ID);
        if cfg == self.cfg {
            return;
        }
        let rotate_changed = cfg.rotate_sec != self.cfg.rotate_sec;
        self.cfg = cfg;
        if rotate_changed {
            self.rotation.due = Some(Instant::now() + self.rotate_interval());
        }
    }

    /// 随机回顾切换间隔。
    fn rotate_interval(&self) -> Duration {
        let seconds = self
            .cfg
            .rotate_sec
            .clamp(ROTATE_SEC_RANGE.0, ROTATE_SEC_RANGE.1);
        Duration::from_secs(seconds as u64)
    }

    /// 距下次切换的秒数（向上取整，0 表示即将切换）。
    fn seconds_to_rotate(&self) -> i32 {
        let Some(due) = self.rotation.due else {
            return 0;
        };
        let millis = due.saturating_duration_since(Instant::now()).as_millis();
        millis.div_ceil(1000).min(600) as i32
    }

    /// 到达间隔后随机取一天；请求在途时跳过本轮。
    fn rotate_if_due(&mut self, ctx: &mut ModuleCtx) {
        let now = Instant::now();
        let Some(due) = self.rotation.due else {
            self.rotation.due = Some(now + self.rotate_interval());
            return;
        };
        if now < due {
            return;
        }
        // 先排下一轮：本轮即使被跳过也不会忙等
        self.rotation.due = Some(now + self.rotate_interval());
        if self.request.is_some() {
            log::debug!("随机回顾：上一轮请求仍在进行，跳过本轮");
            return;
        }

        let date = recall::random_date(
            ctx.now.date_naive(),
            self.rotation.last.as_deref(),
            &mut self.rng,
        );
        self.rotation.last = Some(date.clone());
        if let Some(data) = self.dates.get(&date).cloned() {
            self.data = Some(data);
            self.from_cache = false;
            self.error = None;
            log::debug!("随机回顾命中内存缓存：{date}");
            ctx.egui_ctx.request_repaint();
            return;
        }
        self.start_request(ctx, date);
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

    /// 桌面小窗常驻：启用即显示，停用即隐藏，不通过管理器“打开窗口”按钮打开。
    fn has_window(&self) -> bool {
        false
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
        self.loading = false;
        self.error = None;
        self.request = None;
        self.notice = None;
        self.last_persist = None;
        self.persisted_date = None;
        self.mini_window.reset();
        self.dates.clear();
        self.rotation = Rotation {
            due: Some(Instant::now()),
            last: None,
        };
        self.running = true;
        // 先展示离线缓存（如果有），首帧再触发随机回顾
        self.load_cache(ctx);
        log::info!(
            "网络小新闻模块已启动：桌面小窗常驻，每 {} 秒随机回顾历史新闻，内容溢出时每 {} 秒滚动",
            self.cfg.rotate_sec,
            self.cfg.scroll_sec
        );
    }

    fn stop(&mut self, ctx: &mut ModuleCtx) {
        self.running = false;
        self.loading = false;
        // 丢弃接收端，后台线程在发送时自然结束；缓存文件保留
        self.request = None;
        self.mini_window.reset();
        self.rotation = Rotation::default();
        self.dates.clear();
        log::info!("网络小新闻模块已停止");
        ctx.egui_ctx.request_repaint();
    }

    fn tick(&mut self, ctx: &mut ModuleCtx) {
        if !self.running {
            return;
        }
        self.sync_enabled(ctx);
        self.sync_config(ctx);
        self.poll(ctx);
        self.rotate_if_due(ctx);

        let view = MiniView {
            loading: self.loading,
            data: self.data.as_ref(),
            error: self.error.as_deref(),
            next_rotate_in: self.seconds_to_rotate(),
        };
        let egui_ctx = ctx.egui_ctx.clone();
        let result = self.mini_window.show(&egui_ctx, &view, &self.cfg);

        // 拖动结束：把窗口实际位置反算为锚点偏移写回配置
        if let Some((offset_x, offset_y)) = result.offset {
            if (offset_x, offset_y) != (self.cfg.offset_x, self.cfg.offset_y) {
                self.cfg.offset_x = offset_x;
                self.cfg.offset_y = offset_y;
                ctx.save_module_config(MODULE_ID, &self.cfg);
                log::debug!("新闻小窗位置已记录为偏移 ({offset_x}, {offset_y})");
            }
        }
        // 点击“换一天”：立即触发下一轮随机回顾（请求在途时由轮换逻辑跳过）
        if result.action == WindowAction::Refresh {
            self.rotation.due = Some(Instant::now());
            self.rotate_if_due(ctx);
        }

        // 倒计时与滚动需要持续刷新：加载中加快轮询，其余按固定间隔重绘
        if self.loading {
            ctx.egui_ctx.request_repaint_after(LOADING_REPAINT);
        } else {
            ctx.egui_ctx.request_repaint_after(WINDOW_REPAINT);
        }
    }

    fn settings_ui(&mut self, ui: &mut Ui, ctx: &mut ModuleCtx) {
        // 模块未启用时以配置文件为准，避免用默认值覆盖已保存的配置
        if !self.running {
            self.cfg = ctx.module_config::<NewsConfig>(MODULE_ID).normalized();
        }
        self.sync_enabled(ctx);

        ui.label(
            RichText::new(format!(
                "启用后以桌面小窗常驻显示，每 {} 秒随机回顾过去一年某天的新闻；内容超出窗口高度时每 {} 秒自动滚动。",
                self.cfg.rotate_sec, self.cfg.scroll_sec
            ))
            .small()
            .color(theme::TEXT_WEAK),
        );
        ui.label(
            RichText::new("数据来源：60s API（https://60s.viki.moe/v2/60s），每天更新一次；网络失败时保留当前内容与离线缓存。")
                .small()
                .color(theme::TEXT_WEAK),
        );
        ui.add_space(8.0);

        let mut cfg = self.cfg.clone();
        if config_settings_ui(ui, &mut cfg) {
            self.cfg = cfg.normalized();
            // 启用状态由管理器维护，写回时保留当前值
            self.cfg.enabled = module_enabled(ctx.config, MODULE_ID);
            ctx.save_module_config(MODULE_ID, &self.cfg);
            ctx.egui_ctx.request_repaint();
        }

        ui.add_space(8.0);
        widgets::section(ui, "缓存", |ui| {
            let dir = Self::cache_dir(ctx);
            match cache::load(&dir) {
                Some(entry) => {
                    let time = entry
                        .fetched_local()
                        .map(|time| time.format("%Y-%m-%d %H:%M").to_string())
                        .unwrap_or_else(|| entry.fetched_at.clone());
                    let size = cache::file_size(&dir).unwrap_or(0);
                    ui.label(
                        RichText::new(format!(
                            "离线缓存：{time}，{} 条新闻，{}",
                            entry.data.news.len(),
                            format_size(size)
                        ))
                        .small()
                        .color(theme::TEXT_WEAK),
                    );
                }
                None => {
                    ui.label(
                        RichText::new("离线缓存：暂无")
                            .small()
                            .color(theme::TEXT_WEAK),
                    );
                }
            }
            ui.label(
                RichText::new(format!("内存缓存：{} 天", self.dates.len()))
                    .small()
                    .color(theme::TEXT_WEAK),
            );

            if ui.button("清空缓存").clicked() {
                match cache::clear(&dir) {
                    Ok(()) => {
                        // 当前展示的是离线缓存内容时同步回到无缓存状态
                        if self.from_cache {
                            self.data = None;
                            self.from_cache = false;
                            self.error = None;
                        }
                        self.dates.clear();
                        self.last_persist = None;
                        self.persisted_date = None;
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
        });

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

/// 外观 / 布局 / 内容三个分区的配置控件；返回配置是否有变化。
fn config_settings_ui(ui: &mut Ui, cfg: &mut NewsConfig) -> bool {
    let before = cfg.clone();

    widgets::section(ui, "外观", |ui| {
        widgets::labeled_row(ui, "字体大小", "8 – 32", |ui| {
            widgets::number_field(
                ui,
                "news.font_size",
                &mut cfg.font_size,
                FONT_SIZE_RANGE.0,
                FONT_SIZE_RANGE.1,
                1,
            );
        });
        widgets::color_field(ui, "背景色", &mut cfg.background);
        widgets::color_field(ui, "文字色", &mut cfg.text_color);
    });

    widgets::section(ui, "布局", |ui| {
        widgets::labeled_row(ui, "锚点", "小窗贴合屏幕的九宫格位置", |ui| {
            let labels: Vec<&str> = ANCHORS.iter().map(|(_, label)| *label).collect();
            let mut index = ANCHORS
                .iter()
                .position(|(key, _)| *key == cfg.anchor)
                .unwrap_or(0);
            if widgets::chip_dropdown(ui, "news_anchor", &mut index, &labels) {
                cfg.anchor = ANCHORS[index].0.to_string();
            }
        });
        widgets::labeled_row(
            ui,
            "偏移 X",
            "相对锚点的水平偏移（逻辑像素）",
            |ui| {
                widgets::number_field(
                    ui,
                    "news.offset_x",
                    &mut cfg.offset_x,
                    OFFSET_RANGE.0,
                    OFFSET_RANGE.1,
                    1,
                );
            },
        );
        widgets::labeled_row(
            ui,
            "偏移 Y",
            "相对锚点的垂直偏移（逻辑像素）",
            |ui| {
                widgets::number_field(
                    ui,
                    "news.offset_y",
                    &mut cfg.offset_y,
                    OFFSET_RANGE.0,
                    OFFSET_RANGE.1,
                    1,
                );
            },
        );
        widgets::labeled_row(ui, "宽度", "160 – 1200", |ui| {
            widgets::number_field(
                ui,
                "news.width",
                &mut cfg.width,
                WIDTH_RANGE.0,
                WIDTH_RANGE.1,
                10,
            );
        });
        widgets::labeled_row(ui, "高度", "100 – 1200", |ui| {
            widgets::number_field(
                ui,
                "news.height",
                &mut cfg.height,
                HEIGHT_RANGE.0,
                HEIGHT_RANGE.1,
                10,
            );
        });
        widgets::toggle_row(ui, "始终置顶", "小窗压过其他应用", &mut cfg.topmost);
    });

    widgets::section(ui, "内容", |ui| {
        widgets::labeled_row(
            ui,
            "切换间隔",
            "5 – 600 秒；每轮随机回顾过去一年中的一天",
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
        widgets::labeled_row(
            ui,
            "滚动间隔",
            "1 – 120 秒；内容超出窗口高度时自动向下滚动",
            |ui| {
                widgets::number_field(
                    ui,
                    "news.scroll_sec",
                    &mut cfg.scroll_sec,
                    SCROLL_SEC_RANGE.0,
                    SCROLL_SEC_RANGE.1,
                    1,
                );
                ui.label("秒");
            },
        );
    });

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
        assert!(!module.has_window(), "桌面小窗常驻，不通过按钮打开");
        assert!(module.named_fonts().is_empty(), "使用默认字体");
    }

    #[test]
    fn default_state_is_idle() {
        let module = NewsModule::default();
        assert!(!module.running);
        assert!(!module.loading);
        assert!(module.data.is_none());
        assert!(module.request.is_none());
        assert!(!module.cfg.enabled);
        assert!(module.rotation.due.is_none());
        assert_eq!(module.dates.len(), 0);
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
        module.rotation.due = Some(Instant::now() + Duration::from_secs(9));
        let seconds = module.seconds_to_rotate();
        assert!((8..=9).contains(&seconds), "{seconds}");
    }

    #[test]
    fn should_persist_prefers_today_and_throttles_history() {
        let mut module = NewsModule::default();
        assert!(
            module.should_persist("2026-12-20", "2026-12-20"),
            "当天新闻总是写回"
        );
        assert!(
            module.should_persist("2026-12-19", "2026-12-20"),
            "首次成功写回一份离线缓存"
        );

        // 刚写盘：历史日期在间隔内不重复写盘
        module.last_persist = Some(Instant::now());
        module.persisted_date = Some("2026-12-19".to_string());
        assert!(
            module.should_persist("2026-12-20", "2026-12-20"),
            "当天新闻不受限流"
        );
        assert!(!module.should_persist("2026-12-19", "2026-12-20"));
        assert!(!module.should_persist("2026-12-18", "2026-12-20"));

        // 超过间隔：日期变化才写盘
        module.last_persist = Some(Instant::now() - CACHE_WRITE_INTERVAL - Duration::from_secs(1));
        assert!(
            !module.should_persist("2026-12-19", "2026-12-20"),
            "同一日期不重复写盘"
        );
        assert!(
            module.should_persist("2026-12-18", "2026-12-20"),
            "超过间隔且日期变化后写盘"
        );
    }

    #[test]
    fn format_size_uses_readable_units() {
        assert_eq!(format_size(0), "0 B");
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(2048), "2.0 KB");
        assert_eq!(format_size(3 * 1024 * 1024), "3.0 MB");
    }

    /// 渲染一次配置设置区，返回配置是否被改动。
    fn render_settings(cfg: &mut NewsConfig) -> bool {
        let ctx = egui::Context::default();
        let mut changed = true;
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                changed = config_settings_ui(ui, cfg);
            });
        });
        changed
    }

    #[test]
    fn settings_render_without_changing_config() {
        let mut cfg = NewsConfig::default();
        assert!(!render_settings(&mut cfg), "仅绘制不应改动配置");
        assert_eq!(cfg.anchor, "top-left");
        assert_eq!(cfg.font_size, 12);
        assert_eq!(cfg.width, 320);
        assert_eq!(cfg.height, 300);
        assert_eq!(cfg.rotate_sec, 15);
        assert_eq!(cfg.scroll_sec, 5);
    }
}
