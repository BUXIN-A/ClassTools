//! 倒计时与一言模块。
//!
//! 职责：
//! 1. 读取 `modules.countdown` 配置并在启用时创建常驻的透明倒计时窗口；
//! 2. 每帧计算剩余时间（循环单位按真实日历顺延），交给 [`window`] 绘制；
//! 3. 驱动一言刷新与渐隐渐显（[`hitokoto`]），窗口位置由拖动反算为锚点偏移；
//! 4. 提供设置页：基本 / 外观 / 一言三组，修改立即保存并生效。
//!
//! 模块没有独立“打开窗口”入口：启用即显示倒计时窗口，停用即关闭。

mod config;
mod hitokoto;
mod time;
mod window;

use std::time::Duration;

use chrono::NaiveDateTime;
use egui::{RichText, Ui};

use crate::core::module::{Module, ModuleCtx};
use crate::ui::widgets;

use config::{ANCHORS, CYCLES, CountdownConfig, FORMATS, SIZE_MODES, SOURCES};
use hitokoto::{CATEGORIES, HitokotoManager};
use window::{CountdownWindow, WindowText};

/// 模块 id，同时是配置键 `modules.countdown`。
const MODULE_ID: &str = "countdown";
/// 静止状态下的重绘间隔（毫秒），保证秒位及时刷新。
const IDLE_REPAINT_MS: u64 = 250;

/// 倒计时与一言模块。
pub struct CountdownModule {
    /// 当前生效配置。
    cfg: CountdownConfig,
    /// 解析后的目标时间（解析失败时为默认目标）。
    parsed_target: NaiveDateTime,
    /// 目标时间是否处于解析失败状态（用于只记录一次警告）。
    target_invalid: bool,
    /// 倒计时窗口。
    window: CountdownWindow,
    /// 一言管理器。
    hitokoto: HitokotoManager,
    /// 模块是否已启动。
    running: bool,
}

impl Default for CountdownModule {
    fn default() -> Self {
        let cfg = CountdownConfig::default();
        let parsed_target = time::parse_target(&cfg.target).unwrap_or_else(time::default_target);
        Self {
            cfg,
            parsed_target,
            target_invalid: false,
            window: CountdownWindow::default(),
            hitokoto: HitokotoManager::default(),
            running: false,
        }
    }
}

impl CountdownModule {
    /// 应用配置：规范化枚举与数值，并解析目标时间。
    fn apply(&mut self, cfg: &CountdownConfig) {
        self.cfg = cfg.normalized();
        match time::parse_target(&self.cfg.target) {
            Some(target) => {
                self.parsed_target = target;
                self.target_invalid = false;
            }
            None => {
                if !self.target_invalid {
                    log::warn!(
                        "倒计时目标时间“{}”无法解析，已回退默认目标时间",
                        self.cfg.target
                    );
                    self.target_invalid = true;
                }
                self.parsed_target = time::default_target();
            }
        }
    }
}

impl Module for CountdownModule {
    fn id(&self) -> &'static str {
        MODULE_ID
    }

    fn name(&self) -> &'static str {
        "倒计时"
    }

    fn description(&self) -> &'static str {
        "桌面倒计时与一言"
    }

    /// 倒计时窗口常驻：启用模块即显示，无需单独打开。
    fn has_window(&self) -> bool {
        false
    }

    fn named_fonts(&self) -> Vec<(String, String)> {
        vec![
            ("countdown".to_string(), self.cfg.font.clone()),
            ("hitokoto".to_string(), self.cfg.hitokoto.font.clone()),
        ]
    }

    fn start(&mut self, ctx: &mut ModuleCtx) {
        let cfg: CountdownConfig = ctx.module_config(MODULE_ID);
        self.apply(&cfg);
        self.window.reset();
        self.hitokoto = HitokotoManager::default();
        self.hitokoto.start(ctx, &self.cfg);
        self.running = true;
        log::info!(
            "倒计时模块已启动：目标 {}（循环 {}，格式 {}）",
            self.parsed_target,
            self.cfg.cycle,
            self.cfg.format
        );
    }

    fn stop(&mut self, ctx: &mut ModuleCtx) {
        self.running = false;
        self.hitokoto.stop();
        self.window.reset();
        log::info!("倒计时模块已停止");
        ctx.egui_ctx.request_repaint();
    }

    fn tick(&mut self, ctx: &mut ModuleCtx) {
        if !self.running {
            return;
        }

        let now = ctx.now;
        let target = time::effective_target(self.parsed_target, &self.cfg.cycle, now);
        let remaining = time::remaining_seconds(target, now);
        let main_text =
            time::format_remaining(remaining, &self.cfg.format, self.cfg.include_start_day, now);

        self.hitokoto.tick(ctx, &self.cfg);

        let text = WindowText {
            title: &self.cfg.title,
            main: &main_text,
            hitokoto: self.hitokoto.current(),
            hitokoto_alpha: self.hitokoto.alpha(),
        };
        let egui_ctx = ctx.egui_ctx.clone();
        if let Some((offset_x, offset_y)) = self.window.show(&egui_ctx, &self.cfg, &text) {
            if (offset_x, offset_y) != (self.cfg.offset_x, self.cfg.offset_y) {
                self.cfg.offset_x = offset_x;
                self.cfg.offset_y = offset_y;
                ctx.save_module_config(MODULE_ID, &self.cfg);
                log::debug!("倒计时窗口位置已记录为偏移 ({offset_x}, {offset_y})");
            }
        }

        if self.hitokoto.is_animating() {
            ctx.egui_ctx.request_repaint();
        } else {
            ctx.egui_ctx
                .request_repaint_after(Duration::from_millis(IDLE_REPAINT_MS));
        }
    }

    fn settings_ui(&mut self, ui: &mut Ui, ctx: &mut ModuleCtx) {
        let families: Vec<String> = ctx.fonts().families().to_vec();
        let mut cfg = self.cfg.clone();
        let mut changed = false;

        widgets::section(ui, "基本", |ui| {
            changed |= widgets::text_field(ui, "标题", &mut cfg.title);

            widgets::labeled_row(ui, "目标时间", "格式 YYYY-MM-DD HH:MM:SS", |ui| {
                changed |= ui
                    .add(egui::TextEdit::singleline(&mut cfg.target).desired_width(220.0))
                    .changed();
            });
            if time::parse_target(&cfg.target).is_none() {
                ui.label(
                    RichText::new("目标时间格式无效，运行期将回退默认目标时间")
                        .small()
                        .color(ui.visuals().warn_fg_color),
                );
            }

            let cycle_names = labels(&CYCLES);
            let mut cycle = index_of(&CYCLES, &cfg.cycle);
            widgets::labeled_row(ui, "循环单位", "到期后按真实日历顺延", |ui| {
                if widgets::chip_dropdown(ui, "countdown_cycle", &mut cycle, &cycle_names) {
                    cfg.cycle = CYCLES[cycle].0.to_string();
                    changed = true;
                }
            });

            changed |= widgets::toggle_row(
                ui,
                "计入起始日",
                "剩余天数额外加 1 天",
                &mut cfg.include_start_day,
            );
        });

        widgets::section(ui, "外观", |ui| {
            let format_names = labels(&FORMATS);
            let mut format = index_of(&FORMATS, &cfg.format);
            widgets::labeled_row(ui, "显示格式", "过期显示“已结束”", |ui| {
                if widgets::chip_dropdown(ui, "countdown_format", &mut format, &format_names) {
                    cfg.format = FORMATS[format].0.to_string();
                    changed = true;
                }
            });

            let mut font_size = cfg.font_size;
            if widgets::labeled_row(ui, "字号", "倒计时大字的字号", |ui| {
                widgets::number_field(ui, "countdown_font_size", &mut font_size, 8, 200, 2)
            }) {
                cfg.font_size = font_size;
                changed = true;
            }

            changed |= widgets::font_field(ui, "倒计时字体", &mut cfg.font, &families);
            changed |= widgets::color_field(ui, "背景色", &mut cfg.background);
            changed |= widgets::color_field(ui, "文字色", &mut cfg.text_color);

            let mode_names = labels(&SIZE_MODES);
            let mut size_mode = index_of(&SIZE_MODES, &cfg.size_mode);
            widgets::labeled_row(
                ui,
                "尺寸模式",
                "完全自适应时宽高随文本",
                |ui| {
                    if widgets::chip_dropdown(
                        ui,
                        "countdown_size_mode",
                        &mut size_mode,
                        &mode_names,
                    ) {
                        cfg.size_mode = SIZE_MODES[size_mode].0.to_string();
                        changed = true;
                    }
                },
            );

            let mut width = cfg.width;
            if widgets::labeled_row(ui, "宽度", "固定宽与自定义模式使用", |ui| {
                widgets::number_field(ui, "countdown_width", &mut width, 200, 8000, 10)
            }) {
                cfg.width = width;
                changed = true;
            }

            let mut height = cfg.height;
            if widgets::labeled_row(ui, "高度", "仅自定义模式使用", |ui| {
                widgets::number_field(ui, "countdown_height", &mut height, 60, 8000, 10)
            }) {
                cfg.height = height;
                changed = true;
            }

            let mut radius = cfg.radius;
            if widgets::labeled_row(
                ui,
                "圆角",
                "-1 表示胶囊形，0-60 为圆角半径",
                |ui| widgets::number_field(ui, "countdown_radius", &mut radius, -1, 60, 1),
            ) {
                cfg.radius = radius;
                changed = true;
            }

            changed |= widgets::toggle_row(ui, "始终置顶", "窗口压过其他应用", &mut cfg.topmost);

            let anchor_names = labels(&ANCHORS);
            let mut anchor = index_of(&ANCHORS, &cfg.anchor);
            widgets::labeled_row(ui, "锚点", "窗口贴合屏幕的位置", |ui| {
                if widgets::chip_dropdown(ui, "countdown_anchor", &mut anchor, &anchor_names) {
                    cfg.anchor = ANCHORS[anchor].0.to_string();
                    changed = true;
                }
            });

            let mut offset_x = cfg.offset_x;
            if widgets::labeled_row(ui, "水平偏移", "相对锚点的像素偏移", |ui| {
                widgets::number_field(ui, "countdown_offset_x", &mut offset_x, -10_000, 10_000, 10)
            }) {
                cfg.offset_x = offset_x;
                changed = true;
            }

            let mut offset_y = cfg.offset_y;
            if widgets::labeled_row(ui, "垂直偏移", "相对锚点的像素偏移", |ui| {
                widgets::number_field(ui, "countdown_offset_y", &mut offset_y, -10_000, 10_000, 10)
            }) {
                cfg.offset_y = offset_y;
                changed = true;
            }
        });

        widgets::section(ui, "一言", |ui| {
            let source_names = labels(&SOURCES);
            let mut source = index_of(&SOURCES, &cfg.hitokoto.source);
            widgets::labeled_row(ui, "来源", "本地和网络时随机二选一", |ui| {
                if widgets::chip_dropdown(ui, "hitokoto_source", &mut source, &source_names) {
                    cfg.hitokoto.source = SOURCES[source].0.to_string();
                    changed = true;
                }
            });

            let category_names = labels(&CATEGORIES);
            let mut category = index_of(&CATEGORIES, &cfg.hitokoto.category);
            widgets::labeled_row(ui, "网络类型", "仅网络来源生效", |ui| {
                if widgets::chip_dropdown(ui, "hitokoto_category", &mut category, &category_names) {
                    cfg.hitokoto.category = CATEGORIES[category].0.to_string();
                    changed = true;
                }
            });

            let mut refresh = cfg.hitokoto.refresh_sec;
            if widgets::labeled_row(
                ui,
                "刷新间隔",
                "单位秒，小于等于 0 时按 60 秒",
                |ui| widgets::number_field(ui, "hitokoto_refresh", &mut refresh, 0, 86_400, 5),
            ) {
                cfg.hitokoto.refresh_sec = refresh;
                changed = true;
            }

            changed |= widgets::font_field(ui, "一言字体", &mut cfg.hitokoto.font, &families);
            changed |=
                widgets::toggle_row(ui, "一言加粗", "以字形叠加近似加粗", &mut cfg.hitokoto.bold);
        });

        if changed {
            self.apply(&cfg);
            // 启用状态由管理器维护，写回时保留当前值，避免设置页把模块重新写回启用
            self.cfg.enabled = crate::core::module::module_enabled(ctx.config, MODULE_ID);
            ctx.save_module_config(MODULE_ID, &self.cfg);
            ctx.egui_ctx.request_repaint();
        }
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

    #[test]
    fn module_metadata_is_stable() {
        let module = CountdownModule::default();
        assert_eq!(module.id(), "countdown");
        assert_eq!(module.name(), "倒计时");
        assert_eq!(module.description(), "桌面倒计时与一言");
        assert!(!module.has_window(), "倒计时窗口常驻，不通过按钮打开");
    }

    #[test]
    fn named_fonts_follow_config() {
        let mut module = CountdownModule::default();
        assert_eq!(
            module.named_fonts(),
            vec![
                ("countdown".to_string(), String::new()),
                ("hitokoto".to_string(), String::new())
            ]
        );

        let mut cfg = module.cfg.clone();
        cfg.font = "微软雅黑".to_string();
        cfg.hitokoto.font = "宋体".to_string();
        module.apply(&cfg);
        assert_eq!(
            module.named_fonts(),
            vec![
                ("countdown".to_string(), "微软雅黑".to_string()),
                ("hitokoto".to_string(), "宋体".to_string())
            ]
        );
    }

    #[test]
    fn apply_falls_back_for_invalid_target() {
        let mut module = CountdownModule::default();
        let cfg = CountdownConfig {
            target: "不是时间".to_string(),
            ..CountdownConfig::default()
        };
        module.apply(&cfg);
        assert_eq!(module.parsed_target, time::default_target());
        assert!(module.target_invalid);

        let cfg = CountdownConfig {
            target: "2027-06-07 09:00:00".to_string(),
            ..CountdownConfig::default()
        };
        module.apply(&cfg);
        assert!(!module.target_invalid);
        assert_eq!(
            module.parsed_target,
            time::parse_target("2027-06-07 09:00:00").expect("合法时间")
        );
    }

    #[test]
    fn option_lookup_falls_back_to_first() {
        assert_eq!(index_of(&CYCLES, "month"), 2);
        assert_eq!(index_of(&CYCLES, "unknown"), 0);
        assert_eq!(labels(&FORMATS).len(), 3);
    }
}
