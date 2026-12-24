//! 一文模块：文章池、内置选择器与常驻浮窗。
//!
//! 职责：
//! 1. 读取 `modules.article` 配置并加载 `data\article\*.txt` 文章池；
//! 2. 通过内置选择器（[`selector`]）决定显示哪一篇，已看记录写入 `temp\article\seen.txt`；
//! 3. 每帧绘制一文浮窗（[`window`]），拖动后把位置反算为锚点偏移写回配置；
//! 4. 设置页包含外观 / 布局 / 显示模块三组，选择器配置由统一 schema 自动生成。
//!
//! 模块没有独立“打开窗口”入口：启用即常驻显示，停用即关闭。

mod config;
mod pool;
mod selector;
mod window;

use std::time::{Duration, Instant};

use chrono::{Local, NaiveDate};
use egui::{RichText, Ui};

use crate::core::history::{History, HistoryKind};
use crate::core::module::{Module, ModuleCtx, module_enabled};
use crate::core::paths::Paths;
use crate::ui::{schema, widgets};

use config::{ANCHORS, ArticleConfig, SIZE_MODES};
use pool::ArticlePool;
use selector::{ArticleSelector, SELECTORS, SelectReason, SelectRequest};
use window::ArticleWindow;

/// 模块 id，同时是配置键 `modules.article`。
const MODULE_ID: &str = "article";
/// 跨天检查间隔：选择器只在日期变化时重新判断（week 依赖星期几）。
const DAY_CHECK_INTERVAL: Duration = Duration::from_secs(30);

/// 一文模块。
pub struct ArticleModule {
    /// 当前生效配置。
    cfg: ArticleConfig,
    /// 文章池。
    pool: ArticlePool,
    /// 当前选择器实例。
    selector: Box<dyn ArticleSelector>,
    /// 当前显示的文章下标。
    current: Option<usize>,
    /// 一文窗口。
    window: ArticleWindow,
    /// 模块是否已启动。
    running: bool,
    /// 下次定时刷新时刻（`None` 表示不参与定时刷新）。
    next_refresh: Option<Instant>,
    /// 最近一次确认的本地日期。
    today: NaiveDate,
    /// 上次检查本地日期的时刻。
    last_day_check: Instant,
}

impl Default for ArticleModule {
    fn default() -> Self {
        let mut module = Self {
            cfg: ArticleConfig::default(),
            pool: ArticlePool::default(),
            selector: selector::create("normal"),
            current: None,
            window: ArticleWindow::default(),
            running: false,
            next_refresh: None,
            today: Local::now().date_naive(),
            last_day_check: Instant::now(),
        };
        module.schedule_refresh();
        module
    }
}

impl ArticleModule {
    /// 应用配置：规范化字段，必要时重建选择器，并重排定时刷新。
    fn apply(&mut self, cfg: &ArticleConfig) {
        self.cfg = cfg.normalized();
        let id = self.cfg.selector.clone();
        if self.selector.id() != id {
            self.selector = selector::create(&id);
            log::info!("一文选择器切换为 {id}（{}）", self.selector.name());
        }
        self.schedule_refresh();
    }

    /// 当前选择器的配置（缺失时使用选择器默认值）。
    fn selector_config(&self) -> serde_json::Value {
        self.cfg
            .selectors
            .get(&self.cfg.selector)
            .cloned()
            .unwrap_or_else(|| self.selector.default_config())
    }

    /// 按选择器声明的刷新间隔重排定时刷新；间隔小于等于 0 时不参与定时刷新。
    fn schedule_refresh(&mut self) {
        let seconds = self.selector.refresh_seconds(&self.selector_config());
        self.next_refresh =
            (seconds > 0).then(|| Instant::now() + Duration::from_secs(seconds as u64));
    }

    /// 用各选择器的默认配置补齐缺失项，返回是否有变化。
    fn ensure_selector_configs(&mut self) -> bool {
        let mut changed = false;
        for meta in SELECTORS {
            if !self.cfg.selectors.contains_key(meta.id) {
                let default = selector::default_config_of(meta.id);
                self.cfg.selectors.insert(meta.id.to_string(), default);
                changed = true;
            }
        }
        changed
    }

    /// 重新选择文章并记录已看；`None` 表示当前不应显示一文。
    fn reselect(
        &mut self,
        paths: &Paths,
        history: &mut History,
        reason: SelectReason,
        today: NaiveDate,
    ) {
        if self.pool.is_empty() {
            self.current = None;
            return;
        }

        let picked = {
            let config = self.selector_config();
            let mut request = SelectRequest {
                articles: self.pool.articles(),
                keys: self.pool.keys(),
                history: &mut *history,
                paths,
                config: &config,
                current: self.current,
                reason,
                today,
            };
            self.selector.select(&mut request)
        };

        self.current = picked.filter(|index| *index < self.pool.len());
        match self.current {
            Some(index) => {
                if let Some(text) = self.pool.article(index) {
                    if let Err(err) = history.mark_seen(HistoryKind::Article, text) {
                        log::warn!("记录一文已看失败：{err}");
                    }
                }
                log::debug!(
                    "一文已选择第 {} 篇（共 {} 篇，原因 {:?}）",
                    index + 1,
                    self.pool.len(),
                    reason
                );
            }
            None => log::debug!("一文选择器未返回文章（例如当前日期不属于任何时段）"),
        }
    }
}

impl Module for ArticleModule {
    fn id(&self) -> &'static str {
        MODULE_ID
    }

    fn name(&self) -> &'static str {
        "一文"
    }

    fn description(&self) -> &'static str {
        "桌面文章与选择器"
    }

    /// 一文窗口常驻：启用模块即显示，无需单独打开。
    fn has_window(&self) -> bool {
        false
    }

    fn named_fonts(&self) -> Vec<(String, String)> {
        vec![("article".to_string(), self.cfg.font.clone())]
    }

    fn start(&mut self, ctx: &mut ModuleCtx) {
        let cfg: ArticleConfig = ctx.module_config(MODULE_ID);
        self.apply(&cfg);

        self.pool = ArticlePool::load(ctx.paths());
        self.current = None;
        self.window.reset();
        self.running = true;
        self.today = ctx.now.date_naive();
        self.last_day_check = Instant::now();

        if self.pool.is_empty() {
            log::warn!("一文文章池为空，窗口保持隐藏");
            return;
        }
        log::info!(
            "一文模块已启动：{} 篇文章，选择器 {}（{}）",
            self.pool.len(),
            self.cfg.selector,
            self.selector.name()
        );
        self.reselect(
            ctx.paths,
            &mut *ctx.history,
            SelectReason::Startup,
            self.today,
        );
        self.schedule_refresh();
    }

    fn stop(&mut self, ctx: &mut ModuleCtx) {
        self.running = false;
        self.current = None;
        self.pool = ArticlePool::default();
        self.next_refresh = None;
        self.window.reset();
        log::info!("一文模块已停止");
        ctx.egui_ctx.request_repaint();
    }

    fn tick(&mut self, ctx: &mut ModuleCtx) {
        if !self.running {
            return;
        }
        // 选择器配置缺失时补默认值并写回配置（只在首次补齐时触发一次）
        if self.ensure_selector_configs() {
            self.cfg.enabled = module_enabled(ctx.config, MODULE_ID);
            ctx.save_module_config(MODULE_ID, &self.cfg);
        }
        // 停用或文章池为空时不创建视口，避免残留空窗口
        if !self.cfg.enabled || self.pool.is_empty() {
            self.window.reset();
            return;
        }

        // 每 30 秒检查一次本地日期：跨天后重新判断（week 按星期几切换）
        if self.last_day_check.elapsed() >= DAY_CHECK_INTERVAL {
            self.last_day_check = Instant::now();
            let today = ctx.now.date_naive();
            if today != self.today {
                self.today = today;
                log::info!("一文检测到跨天（{today}），重新判断显示内容");
                self.reselect(ctx.paths, &mut *ctx.history, SelectReason::Config, today);
                self.schedule_refresh();
            }
        }

        if self.next_refresh.is_some_and(|due| Instant::now() >= due) {
            self.reselect(
                ctx.paths,
                &mut *ctx.history,
                SelectReason::Refresh,
                self.today,
            );
            self.schedule_refresh();
        }

        let Some(index) = self.current else {
            return;
        };
        let Some(text) = self.pool.article(index) else {
            log::warn!("一文当前下标 {index} 超出文章池范围，已隐藏窗口");
            self.current = None;
            return;
        };

        let egui_ctx = ctx.egui_ctx.clone();
        if let Some((offset_x, offset_y)) = self.window.show(&egui_ctx, &self.cfg, text) {
            if (offset_x, offset_y) != (self.cfg.offset_x, self.cfg.offset_y) {
                self.cfg.offset_x = offset_x;
                self.cfg.offset_y = offset_y;
                self.cfg.enabled = module_enabled(ctx.config, MODULE_ID);
                ctx.save_module_config(MODULE_ID, &self.cfg);
                log::debug!("一文窗口位置已记录为偏移 ({offset_x}, {offset_y})");
            }
        }
    }

    fn on_config_changed(&mut self, ctx: &mut ModuleCtx) {
        if !self.running {
            return;
        }
        let cfg: ArticleConfig = ctx.module_config(MODULE_ID);
        self.apply(&cfg);
        let today = ctx.now.date_naive();
        self.reselect(ctx.paths, &mut *ctx.history, SelectReason::Config, today);
        ctx.egui_ctx.request_repaint();
    }

    fn settings_ui(&mut self, ui: &mut Ui, ctx: &mut ModuleCtx) {
        // 模块未启用时以配置文件为准，避免用默认值覆盖已保存的配置
        if !self.running {
            let stored: ArticleConfig = ctx.module_config(MODULE_ID);
            self.cfg = stored.normalized();
        }

        let families: Vec<String> = ctx.fonts().families().to_vec();
        let mut cfg = self.cfg.clone();
        let mut changed = false;
        let mut refresh_now = false;

        widgets::section(ui, "外观", |ui| {
            changed |= widgets::font_field(ui, "字体", &mut cfg.font, &families);

            let mut font_size = cfg.font_size;
            if widgets::labeled_row(ui, "字号", "文章正文字号", |ui| {
                widgets::number_field(ui, "article_font_size", &mut font_size, 8, 96, 1)
            }) {
                cfg.font_size = font_size;
                changed = true;
            }

            changed |= widgets::color_field(ui, "背景色", &mut cfg.background);
            changed |= widgets::color_field(ui, "文字色", &mut cfg.text_color);
        });

        ui.add_space(10.0);
        widgets::section(ui, "布局", |ui| {
            let anchor_names = labels(&ANCHORS);
            let mut anchor = index_of(&ANCHORS, &cfg.anchor);
            widgets::labeled_row(ui, "锚点", "窗口贴合屏幕的位置", |ui| {
                if widgets::chip_dropdown(ui, "article_anchor", &mut anchor, &anchor_names) {
                    cfg.anchor = ANCHORS[anchor].0.to_string();
                    changed = true;
                }
            });

            let mut offset_x = cfg.offset_x;
            if widgets::labeled_row(ui, "水平偏移", "相对锚点的像素偏移", |ui| {
                widgets::number_field(ui, "article_offset_x", &mut offset_x, -10_000, 10_000, 10)
            }) {
                cfg.offset_x = offset_x;
                changed = true;
            }

            let mut offset_y = cfg.offset_y;
            if widgets::labeled_row(ui, "垂直偏移", "相对锚点的像素偏移", |ui| {
                widgets::number_field(ui, "article_offset_y", &mut offset_y, -10_000, 10_000, 10)
            }) {
                cfg.offset_y = offset_y;
                changed = true;
            }

            let mode_names = labels(&SIZE_MODES);
            let mut size_mode = index_of(&SIZE_MODES, &cfg.size_mode);
            widgets::labeled_row(
                ui,
                "尺寸模式",
                "完全自适应的宽度不超过工作区 80%",
                |ui| {
                    if widgets::chip_dropdown(ui, "article_size_mode", &mut size_mode, &mode_names)
                    {
                        cfg.size_mode = SIZE_MODES[size_mode].0.to_string();
                        changed = true;
                    }
                },
            );

            let mut width = cfg.width;
            if widgets::labeled_row(ui, "宽度", "固定宽与自定义模式使用", |ui| {
                widgets::number_field(ui, "article_width", &mut width, 180, 4000, 10)
            }) {
                cfg.width = width;
                changed = true;
            }

            let mut height = cfg.height;
            if widgets::labeled_row(ui, "高度", "仅自定义模式使用", |ui| {
                widgets::number_field(ui, "article_height", &mut height, 120, 4000, 10)
            }) {
                cfg.height = height;
                changed = true;
            }

            let mut radius = cfg.radius;
            if widgets::labeled_row(ui, "圆角", "0 为直角，范围 0-60 px", |ui| {
                widgets::number_field(ui, "article_radius", &mut radius, 0, 60, 1)
            }) {
                cfg.radius = radius;
                changed = true;
            }

            changed |= widgets::toggle_row(ui, "始终置顶", "窗口压过其他应用", &mut cfg.topmost);
        });

        ui.add_space(10.0);
        widgets::section(ui, "显示模块", |ui| {
            let names: Vec<&str> = SELECTORS.iter().map(|meta| meta.name).collect();
            let mut index = SELECTORS
                .iter()
                .position(|meta| meta.id == cfg.selector)
                .unwrap_or(0);
            widgets::labeled_row(ui, "选择器", "决定显示哪一篇一文", |ui| {
                if widgets::chip_dropdown(ui, "article_selector", &mut index, &names) {
                    let id = SELECTORS[index].id.to_string();
                    if id != cfg.selector {
                        cfg.selector = id;
                        changed = true;
                    }
                }
            });

            // 选择器配置由 schema 自动生成表单；缺失时先补默认值再写回
            let instance = selector::create(&cfg.selector);
            ui.label(
                RichText::new(instance.description())
                    .small()
                    .color(crate::core::theme::TEXT_WEAK),
            );
            ui.add_space(6.0);

            let mut entry = cfg
                .selectors
                .get(&cfg.selector)
                .cloned()
                .unwrap_or_else(|| instance.default_config());
            if schema::schema_form(ui, &instance.schema(), &mut entry) {
                cfg.selectors.insert(cfg.selector.clone(), entry.clone());
                changed = true;
            }
            if let Some(text) = instance.warning(&entry) {
                ui.label(
                    RichText::new(text)
                        .small()
                        .color(ui.visuals().warn_fg_color),
                );
            }

            ui.add_space(6.0);
            if ui.button("立即换一篇").clicked() {
                refresh_now = true;
            }
        });

        if !changed && !refresh_now {
            return;
        }

        let selectors_changed = cfg.selectors != self.cfg.selectors;
        self.apply(&cfg);
        self.ensure_selector_configs();
        // 启用状态由管理器维护，写回时保留当前值
        self.cfg.enabled = module_enabled(ctx.config, MODULE_ID);
        ctx.save_module_config(MODULE_ID, &self.cfg);

        if self.running {
            let reason = if refresh_now {
                SelectReason::Refresh
            } else {
                SelectReason::Config
            };
            let today = ctx.now.date_naive();
            self.reselect(ctx.paths, &mut *ctx.history, reason, today);
            self.schedule_refresh();
            if selectors_changed {
                log::info!("一文选择器配置已更新（{}）", self.cfg.selector);
            }
        }
        ctx.egui_ctx.request_repaint();
    }
}

/// 下拉选项显示名。
fn labels<'a>(options: &'a [(&'a str, &'a str)]) -> Vec<&'a str> {
    options.iter().map(|(_, label)| *label).collect()
}

/// 键值在选项表中的下标（未知键回退 0）。
fn index_of(options: &[(&str, &str)], value: &str) -> usize {
    options
        .iter()
        .position(|(key, _)| *key == value)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn module_metadata_is_stable() {
        let module = ArticleModule::default();
        assert_eq!(module.id(), "article");
        assert_eq!(module.name(), "一文");
        assert_eq!(module.description(), "桌面文章与选择器");
        assert!(!module.has_window(), "一文窗口常驻，不通过按钮打开");
    }

    #[test]
    fn named_fonts_follow_config() {
        let mut module = ArticleModule::default();
        assert_eq!(
            module.named_fonts(),
            vec![("article".to_string(), String::new())]
        );

        let cfg = ArticleConfig {
            font: "楷体".to_string(),
            ..ArticleConfig::default()
        };
        module.apply(&cfg);
        assert_eq!(
            module.named_fonts(),
            vec![("article".to_string(), "楷体".to_string())]
        );
    }

    #[test]
    fn apply_switches_selector_and_schedule() {
        let mut module = ArticleModule::default();
        assert_eq!(module.selector.id(), "normal");
        assert!(module.next_refresh.is_some(), "normal 默认参与定时刷新");

        let cfg = ArticleConfig {
            selector: "week".to_string(),
            ..ArticleConfig::default()
        };
        module.apply(&cfg);
        assert_eq!(module.selector.id(), "week");
        assert!(module.next_refresh.is_none(), "week 只在跨天时刷新");

        // 未知选择器回退 normal
        let cfg = ArticleConfig {
            selector: "third-party".to_string(),
            ..ArticleConfig::default()
        };
        module.apply(&cfg);
        assert_eq!(module.cfg.selector, "normal");
        assert_eq!(module.selector.id(), "normal");
    }

    #[test]
    fn ensures_default_selector_configs() {
        let mut module = ArticleModule::default();
        assert!(module.ensure_selector_configs(), "首次应补齐默认配置");
        assert!(module.cfg.selectors.contains_key("normal"));
        assert!(module.cfg.selectors.contains_key("week"));
        assert!(!module.ensure_selector_configs(), "已补齐时不重复写入");
        assert_eq!(
            module.selector_config(),
            json!({ "refresh_sec": 300 }),
            "当前选择器为 normal"
        );
    }

    #[test]
    fn selector_config_falls_back_to_default() {
        let module = ArticleModule::default();
        // 配置缺失时不 panic，使用选择器默认值
        assert_eq!(module.selector_config(), json!({ "refresh_sec": 300 }));
    }

    #[test]
    fn option_lookup_falls_back_to_first() {
        assert_eq!(index_of(&ANCHORS, "center-right"), 5);
        assert_eq!(index_of(&ANCHORS, "unknown"), 0);
        assert_eq!(
            labels(&SIZE_MODES),
            vec!["固定宽 自适应高", "完全自适应", "自定义"]
        );
    }
}
