//! 班级工具模块：悬浮球 + 班级抽取 + 黑板。
//!
//! 职责：
//! 1. 读取 `modules.class_tools` 配置（[`config::ClassToolsConfig`]）并规范化；
//! 2. 启用后显示始终置顶的圆形悬浮球（[`ball`]），拖动位置写回配置；
//! 3. 点击悬浮球环形展开已启用工具，点击图标打开对应工具并收起悬浮球；
//! 4. 驱动班级抽取（[`picker`]）与黑板（[`blackboard`]）窗口，任一报告配置变化即保存；
//! 5. 黑板打开期间隐藏悬浮球，模块停止时关闭全部窗口。
//!
//! 悬浮球与工具窗口相互独立：工具窗口由各自的 `is_open` 控制显隐，
//! 悬浮球只在模块启用且黑板未打开时绘制。班级抽取与黑板当前为固定接口的桩实现，
//! 后续任务只替换 `picker/` 与 `blackboard/` 两个子目录。
//!
//! 模块没有独立“打开窗口”入口：启用即显示悬浮球，停用即全部关闭。

mod ball;
mod ball_native;
mod blackboard;
mod config;
mod picker;

use egui::{Pos2, RichText, Ui};

use crate::core::module::{Module, ModuleCtx, module_enabled};
use crate::core::theme;
use crate::ui::widgets;

use ball::{BallEvent, BallWindow, Tool};
use blackboard::BlackboardTool;
use config::{BALL_OPACITY_RANGE, BALL_SIZE_RANGE, BallConfig, ClassToolsConfig};
use picker::PickerTool;

/// 模块 id，同时是配置键 `modules.class_tools`。
const MODULE_ID: &str = "class_tools";

/// 班级工具模块。
#[derive(Default)]
pub struct ClassToolsModule {
    /// 当前生效配置。
    cfg: ClassToolsConfig,
    /// 悬浮球窗口。
    ball: BallWindow,
    /// 班级抽取工具。
    picker: PickerTool,
    /// 黑板工具。
    blackboard: BlackboardTool,
    /// 模块是否已启动。
    running: bool,
}

impl ClassToolsModule {
    /// 当前需要在展开环中显示的工具（按配置顺序，从 12 点方向顺时针排列）。
    fn active_tools(&self) -> Vec<Tool> {
        let mut tools = Vec::new();
        if self.cfg.ball.picker {
            tools.push(Tool::Picker);
        }
        if self.cfg.ball.blackboard {
            tools.push(Tool::Blackboard);
        }
        tools
    }

    /// 拖动结束后记录球位置；位置未变化时不写配置。
    fn apply_ball_position(&mut self, ctx: &mut ModuleCtx, pos: Pos2) {
        let unchanged = self.cfg.ball.x.is_some_and(|x| (x - pos.x).abs() < 0.5)
            && self.cfg.ball.y.is_some_and(|y| (y - pos.y).abs() < 0.5);
        if unchanged {
            return;
        }
        self.cfg.ball.x = Some(pos.x);
        self.cfg.ball.y = Some(pos.y);
        ctx.save_module_config(MODULE_ID, &self.cfg);
        log::debug!("悬浮球位置已记录为 ({:.0}, {:.0})", pos.x, pos.y);
    }
}

/// 把悬浮球位置恢复为默认（主屏工作区右侧居中）。
fn reset_ball_position(ball: &mut BallConfig, ppp: f32) {
    let work = ball::work_area_points(ppp.max(0.5));
    let pos = ball::default_position(work, ball.size);
    ball.x = Some(pos.x);
    ball.y = Some(pos.y);
}

impl Module for ClassToolsModule {
    fn id(&self) -> &'static str {
        MODULE_ID
    }

    fn name(&self) -> &'static str {
        "班级工具"
    }

    fn description(&self) -> &'static str {
        "悬浮球、班级抽取与黑板"
    }

    /// 悬浮球常驻：启用模块即显示，无需单独打开。
    fn has_window(&self) -> bool {
        false
    }

    fn start(&mut self, ctx: &mut ModuleCtx) {
        let stored: ClassToolsConfig = ctx.module_config(MODULE_ID);
        let mut cfg = stored.normalized();
        // 启用状态由管理器维护，读取时以配置为准
        cfg.enabled = module_enabled(ctx.config, MODULE_ID);
        let mut changed = cfg != stored;

        // 首次运行或位置被重置：放到主屏工作区右侧居中
        if cfg.ball.x.is_none() || cfg.ball.y.is_none() {
            reset_ball_position(&mut cfg.ball, ctx.egui_ctx.pixels_per_point());
            changed = true;
        }

        if changed {
            ctx.save_module_config(MODULE_ID, &cfg);
        }
        self.cfg = cfg;
        self.ball.reset();
        self.picker.close();
        self.blackboard.close();
        self.running = true;
        log::info!(
            "班级工具模块已启动：悬浮球工具 {} 个，直径 {:.0}，不透明度 {:.2}",
            self.active_tools().len(),
            self.cfg.ball.size,
            self.cfg.ball.opacity
        );
    }

    fn stop(&mut self, ctx: &mut ModuleCtx) {
        self.running = false;
        self.picker.close();
        self.blackboard.close();
        self.ball.reset();
        log::info!("班级工具模块已停止");
        ctx.egui_ctx.request_repaint();
    }

    fn tick(&mut self, ctx: &mut ModuleCtx) {
        if !self.running {
            return;
        }
        self.cfg.enabled = module_enabled(ctx.config, MODULE_ID);

        // 工具窗口各自负责显隐；任一报告配置变化即写回（含 `enabled`）
        let mut changed = false;
        changed |= self
            .picker
            .ui(&ctx.egui_ctx, &mut self.cfg.picker, ctx.paths);
        changed |= self
            .blackboard
            .ui(&ctx.egui_ctx, &mut self.cfg.blackboard, ctx.paths);
        if changed {
            ctx.save_module_config(MODULE_ID, &self.cfg);
        }

        // 模块停用或黑板打开期间不绘制悬浮球
        if !self.cfg.enabled || self.blackboard.is_open() {
            self.ball.suspend();
            return;
        }

        let tools = self.active_tools();
        let Some(event) = self.ball.sync(&ctx.egui_ctx, &self.cfg.ball, &tools) else {
            return;
        };
        match event {
            BallEvent::Open(tool) => {
                match tool {
                    Tool::Picker => self.picker.open(),
                    Tool::Blackboard => self.blackboard.open(),
                }
                self.ball.collapse(self.cfg.ball.animation);
                // 黑板是全屏置顶窗口，打开后立刻隐藏悬浮球，避免它压在黑板上
                if tool == Tool::Blackboard {
                    self.ball.suspend();
                }
                log::info!("从悬浮球打开工具：{}", tool.label());
            }
            BallEvent::Moved(pos) => self.apply_ball_position(ctx, pos),
        }
    }

    fn settings_ui(&mut self, ui: &mut Ui, ctx: &mut ModuleCtx) {
        // 模块未启用时以配置文件为准，避免用默认值覆盖已保存的配置
        if !self.running {
            self.cfg = ctx
                .module_config::<ClassToolsConfig>(MODULE_ID)
                .normalized();
        }

        let before = self.cfg.clone();
        let mut cfg = self.cfg.clone();
        let mut changed = false;

        widgets::section(ui, "悬浮球", |ui| {
            widgets::labeled_row(
                ui,
                "悬浮球大小",
                "直径 40 – 128 逻辑像素",
                |ui| {
                    changed |= ui
                        .add(
                            egui::Slider::new(
                                &mut cfg.ball.size,
                                BALL_SIZE_RANGE.0..=BALL_SIZE_RANGE.1,
                            )
                            .fixed_decimals(0)
                            .suffix(" px"),
                        )
                        .changed();
                },
            );

            widgets::labeled_row(ui, "不透明度", "0.5 – 1.0，越高越清晰", |ui| {
                changed |= ui
                    .add(
                        egui::Slider::new(
                            &mut cfg.ball.opacity,
                            BALL_OPACITY_RANGE.0..=BALL_OPACITY_RANGE.1,
                        )
                        .fixed_decimals(2),
                    )
                    .changed();
            });

            changed |= widgets::toggle_row(
                ui,
                "展开动画",
                "关闭后展开与收起立即切换",
                &mut cfg.ball.animation,
            );

            ui.label(
                RichText::new("展开环中的工具")
                    .small()
                    .color(theme::TEXT_WEAK),
            );
            changed |= widgets::toggle_row(
                ui,
                Tool::Picker.label(),
                "在悬浮球展开时显示",
                &mut cfg.ball.picker,
            );
            changed |= widgets::toggle_row(
                ui,
                Tool::Blackboard.label(),
                "在悬浮球展开时显示",
                &mut cfg.ball.blackboard,
            );

            if ui.button("重置悬浮球位置").clicked() {
                reset_ball_position(&mut cfg.ball, ctx.egui_ctx.pixels_per_point());
                changed = true;
            }
            ui.label(
                RichText::new("拖动悬浮球可移动位置，单击展开工具；大小修改后立即生效")
                    .small()
                    .color(theme::TEXT_WEAK),
            );
        });

        ui.add_space(10.0);
        widgets::section(ui, "班级抽取", |ui| {
            self.picker.settings_ui(ui, &mut cfg.picker);
        });

        ui.add_space(10.0);
        widgets::section(ui, "黑板", |ui| {
            self.blackboard.settings_ui(ui, &mut cfg.blackboard);
        });

        if !changed {
            // 工具设置页（班级抽取 / 黑板）直接改配置副本而不返回变化，
            // 这里统一比较绘制前后的配置，避免设置页修改不落盘
            changed = cfg != before;
        }
        if !changed {
            return;
        }
        self.cfg = cfg.normalized();
        // 启用状态由管理器维护，写回时保留当前值
        self.cfg.enabled = module_enabled(ctx.config, MODULE_ID);
        ctx.save_module_config(MODULE_ID, &self.cfg);
        ctx.egui_ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_metadata_is_stable() {
        let module = ClassToolsModule::default();
        assert_eq!(module.id(), "class_tools");
        assert_eq!(module.name(), "班级工具");
        assert_eq!(module.description(), "悬浮球、班级抽取与黑板");
        assert!(!module.has_window(), "悬浮球常驻，不通过按钮打开");
        assert!(module.named_fonts().is_empty(), "使用默认字体");
        assert!(!module.running);
    }

    #[test]
    fn active_tools_follow_ball_switches() {
        let mut module = ClassToolsModule::default();
        assert_eq!(
            module.active_tools(),
            vec![Tool::Picker, Tool::Blackboard],
            "默认两个工具都参与展开"
        );

        module.cfg.ball.picker = false;
        assert_eq!(module.active_tools(), vec![Tool::Blackboard]);

        module.cfg.ball.blackboard = false;
        assert!(module.active_tools().is_empty());
    }

    #[test]
    fn reset_ball_position_uses_default_layout() {
        let mut cfg = BallConfig {
            x: Some(-500.0),
            y: Some(-500.0),
            ..BallConfig::default()
        };
        reset_ball_position(&mut cfg, 1.0);

        let work = ball::work_area_points(1.0);
        let expected = ball::default_position(work, cfg.size);
        assert_eq!(cfg.x, Some(expected.x));
        assert_eq!(cfg.y, Some(expected.y));
    }
}
