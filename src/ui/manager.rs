//! 管理器窗口：左侧模块导航 + 右侧滚动内容。
//!
//! 页面包括总览（显示位置检查、开机自启、日志、临时数据、清理策略、目录）、
//! 各模块配置页（由注册表自动生成）与关于页。
//! 导航与页面状态保存在 [`ManagerState`]，不持久化。
//! 页面内容全部沿用 [`crate::core::theme`] 的深色配色与 [`widgets`] 的自绘控件。

use egui::{
    Align, Align2, Color32, CornerRadius, FontId, Layout, Margin, Rect, RichText, Sense, Ui, Vec2,
    pos2, vec2,
};

use crate::core::VERSION;
use crate::core::autostart;
use crate::core::config::AppConfig;
use crate::core::fonts::FontService;
use crate::core::history::{History, HistoryKind};
use crate::core::http::HttpClient;
use crate::core::logging;
use crate::core::module::{Module, ModuleCtx, module_enabled};
use crate::core::paths::Paths;
use crate::core::theme;
use crate::core::update::REPOSITORY_URL;
use crate::ui::icons::{self, Icon};
use crate::ui::layout_check;
use crate::ui::widgets;

/// 导航页面。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    /// 总览。
    Overview,
    /// 第 n 个模块的配置页（索引对应注册顺序）。
    Module(usize),
    /// 关于。
    About,
}

/// 管理器界面状态（不持久化）。
pub struct ManagerState {
    page: Page,
    last_page: Page,
    autostart_loaded: bool,
    autostart_enabled: bool,
    autostart_error: Option<String>,
    notice: Option<String>,
    pending_toggle: Option<(usize, bool)>,
    update_requested: bool,
    exit_requested: bool,
}

impl Default for ManagerState {
    fn default() -> Self {
        Self {
            page: Page::Overview,
            last_page: Page::Overview,
            autostart_loaded: false,
            autostart_enabled: false,
            autostart_error: None,
            notice: None,
            pending_toggle: None,
            update_requested: false,
            exit_requested: false,
        }
    }
}

impl ManagerState {
    /// 当前页面（供外部检查）。
    pub fn page(&self) -> Page {
        self.page
    }

    /// 取出界面请求的模块启停切换，交给 App 执行。
    pub fn take_toggle(&mut self) -> Option<(usize, bool)> {
        self.pending_toggle.take()
    }

    /// 关于页请求打开更新窗口。
    pub fn request_update(&mut self) {
        self.update_requested = true;
    }

    /// 取出“打开更新窗口”请求，交给 App 执行。
    pub fn take_update_request(&mut self) -> bool {
        std::mem::take(&mut self.update_requested)
    }

    /// 关于页请求退出程序。
    pub fn request_exit(&mut self) {
        self.exit_requested = true;
    }

    /// 取出“退出程序”请求，交给 App 执行。
    pub fn take_exit_request(&mut self) -> bool {
        std::mem::take(&mut self.exit_requested)
    }

    /// 写入一条操作结果提示。
    pub fn set_notice(&mut self, text: impl Into<String>) {
        self.notice = Some(text.into());
    }
}

/// 管理器绘制所需的全部外部数据。
pub struct ManagerContext<'a> {
    /// 界面状态。
    pub state: &'a mut ManagerState,
    /// 路径服务。
    pub paths: &'a Paths,
    /// 应用配置。
    pub config: &'a mut AppConfig,
    /// 历史记录服务。
    pub history: &'a mut History,
    /// 网络客户端。
    pub http: &'a HttpClient,
    /// 字体服务。
    pub fonts: &'a FontService,
    /// 全部模块（注册顺序）。
    pub modules: &'a mut [Box<dyn Module>],
    /// 配置脏标记。
    pub dirty: &'a mut bool,
    /// 管理器窗口是否可见。
    pub visible: bool,
}

/// 页面渲染所需的共享数据。
struct PageEnv<'a> {
    paths: &'a Paths,
    config: &'a mut AppConfig,
    history: &'a mut History,
    http: &'a HttpClient,
    fonts: &'a FontService,
    modules: &'a mut [Box<dyn Module>],
    dirty: &'a mut bool,
    visible: bool,
}

/// 绘制管理器窗口。
pub fn show(ctx: &egui::Context, mgr: &mut ManagerContext<'_>) {
    // 切换页面时复位一次性状态：自启状态重新读注册表，提示信息清空
    if mgr.state.page != mgr.state.last_page {
        mgr.state.last_page = mgr.state.page;
        mgr.state.autostart_loaded = false;
        mgr.state.notice = None;
    }

    egui::SidePanel::left(NAV_ID)
        .resizable(false)
        .exact_width(NAV_WIDTH)
        .frame(nav_frame())
        .show(ctx, |ui| nav(ui, &mut mgr.state.page, mgr.modules));

    let page = mgr.state.page;
    egui::CentralPanel::default()
        .frame(content_frame())
        .show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let mut env = PageEnv {
                        paths: mgr.paths,
                        config: &mut *mgr.config,
                        history: &mut *mgr.history,
                        http: mgr.http,
                        fonts: mgr.fonts,
                        modules: &mut *mgr.modules,
                        dirty: &mut *mgr.dirty,
                        visible: mgr.visible,
                    };
                    match page {
                        Page::Overview => overview_page(ui, mgr.state, &mut env),
                        Page::Module(index) => module_page(ui, mgr.state, &mut env, index),
                        Page::About => about_page(ui, mgr.state, &mut env),
                    }
                });
        });
}

/// 左侧导航栏：品牌区、分组标签与导航项。
fn nav(ui: &mut Ui, page: &mut Page, modules: &[Box<dyn Module>]) {
    brand(ui);
    ui.add_space(18.0);

    nav_group_label(ui, "通用");
    nav_item(ui, Icon::Settings, "总览", Page::Overview, page);

    ui.add_space(8.0);
    nav_group_label(ui, "模块");
    for (index, module) in modules.iter().enumerate() {
        nav_item(
            ui,
            module_icon(module.id()),
            module.name(),
            Page::Module(index),
            page,
        );
    }

    ui.add_space(8.0);
    nav_group_label(ui, "其他");
    nav_item(ui, Icon::Link, "关于", Page::About, page);
}

/// 品牌区：应用名 + 版本徽标。
fn brand(ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("ClassTools")
                .size(BRAND_SIZE)
                .strong()
                .color(theme::TEXT),
        );
        egui::Frame::NONE
            .fill(theme::ACCENT.gamma_multiply(0.22))
            .corner_radius(CornerRadius::same(BADGE_RADIUS))
            .inner_margin(Margin::symmetric(BADGE_PADDING_X, BADGE_PADDING_Y))
            .show(ui, |ui| {
                ui.label(
                    RichText::new(format!("v{VERSION}"))
                        .size(BADGE_TEXT_SIZE)
                        .strong()
                        .color(theme::LINK),
                );
            });
    });
}

/// 导航分组标签：小字弱化并向右缩进，与导航图标左缘对齐。
fn nav_group_label(ui: &mut Ui, text: &str) {
    let (rect, _) = ui.allocate_exact_size(
        vec2(ui.available_width(), GROUP_LABEL_HEIGHT),
        Sense::hover(),
    );
    if ui.is_rect_visible(rect) {
        ui.painter().text(
            pos2(rect.left() + NAV_GROUP_INDENT, rect.center().y),
            Align2::LEFT_CENTER,
            text,
            FontId::proportional(GROUP_LABEL_SIZE),
            theme::TEXT_WEAK,
        );
    }
}

/// 模块 id → 导航图标。
fn module_icon(id: &str) -> Icon {
    match id {
        "countdown" => Icon::Timer,
        "article" => Icon::Article,
        "news" => Icon::News,
        "class_tools" => Icon::People,
        _ => Icon::Settings,
    }
}

/// 单个导航项：图标 + 名称，选中时为强调色胶囊并带左侧指示条，悬停柔和渐显。
fn nav_item(ui: &mut Ui, icon: Icon, text: &str, item: Page, current: &mut Page) {
    let selected = *current == item;
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), NAV_ITEM_HEIGHT), Sense::click());

    // 悬停过渡：从 0 平滑到 1，离开时反向
    let hover_t = ui.ctx().animate_bool_with_time(
        response.id.with("hover"),
        response.hovered() && !selected,
        NAV_HOVER_ANIMATION,
    );

    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let pill = rect.shrink2(vec2(NAV_PILL_INSET_X, 0.0));
        let pill_radius = CornerRadius::same(NAV_PILL_RADIUS);

        if selected {
            // 选中：强调色胶囊 + 左侧指示条
            let indicator = Rect::from_center_size(
                pos2(rect.left() + NAV_INDICATOR_WIDTH * 0.5, rect.center().y),
                vec2(NAV_INDICATOR_WIDTH, NAV_INDICATOR_HEIGHT),
            );
            painter.rect_filled(indicator, CornerRadius::same(2), theme::ACCENT);
            painter.rect_filled(pill, pill_radius, theme::ACCENT);
        } else if hover_t > 0.0 {
            painter.rect_filled(pill, pill_radius, fade(theme::HOVER, hover_t));
        }

        let icon_color = if selected {
            Color32::WHITE
        } else if response.hovered() {
            theme::TEXT
        } else {
            theme::TEXT_WEAK
        };
        let text_color = if selected {
            Color32::WHITE
        } else {
            theme::TEXT
        };
        let icon_rect = Rect::from_center_size(
            pos2(pill.left() + NAV_ICON_INSET, rect.center().y),
            Vec2::splat(NAV_ICON_SIZE),
        );
        icons::paint(painter, icon_rect, icon, icon_color, 1.6);
        painter.text(
            pos2(icon_rect.right() + NAV_TEXT_GAP, rect.center().y),
            Align2::LEFT_CENTER,
            text,
            FontId::proportional(NAV_TEXT_SIZE),
            text_color,
        );
    }

    if response.clicked() {
        *current = item;
    }
}

/// 按透明度系数淡化颜色（用于悬停过渡）。
fn fade(color: Color32, factor: f32) -> Color32 {
    let alpha = (f32::from(color.a()) * factor.clamp(0.0, 1.0)).round() as u8;
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

/// 行内小图标：与相邻文字同一行、垂直居中对齐。
fn inline_icon(ui: &mut Ui, icon: Icon, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(INLINE_ICON_SIZE), Sense::hover());
    icons::paint(ui.painter(), rect, icon, color, 1.5);
}

/// 总览页：按“显示位置检查 / 启动 / 日志 / 临时数据 / 清理策略 / 目录”分节排列，
/// 每节一个卡片，便于后续继续追加新的检查项。
fn overview_page(ui: &mut Ui, state: &mut ManagerState, env: &mut PageEnv<'_>) {
    let PageEnv {
        paths,
        config,
        history,
        dirty,
        ..
    } = env;
    let paths: &Paths = paths;
    let config: &mut AppConfig = config;
    let history: &History = history;
    let dirty: &mut bool = dirty;

    widgets::page_header(ui, "总览", "启动、日志与临时数据的全局设置");
    ui.add_space(HEADER_GAP);

    // 显示位置检查：每次绘制按当前配置实时估算（纯计算，开销很小）
    let work_area = layout_check::work_area_points(ui.pixels_per_point());
    let slots = layout_check::enabled_slots(config, work_area);
    let overlaps = layout_check::find_overlaps(&slots);
    widgets::section(ui, "显示位置检查", |ui| {
        if overlaps.is_empty() {
            let names: Vec<&str> = slots.iter().map(|slot| slot.name).collect();
            let text = if names.is_empty() {
                "未发现桌面组件位置重叠（当前没有启用的桌面组件）".to_string()
            } else {
                format!("未发现桌面组件位置重叠（参与检查：{}）", names.join("、"))
            };
            ui.label(RichText::new(text).color(theme::TEXT_WEAK));
        } else {
            for (first, second) in &overlaps {
                ui.label(
                    RichText::new(format!(
                        "「{first}」与「{second}」位置可能重叠，请在对应模块页调整锚点、偏移或拖动位置"
                    ))
                    .color(ui.visuals().warn_fg_color),
                );
            }
        }
        ui.add_space(2.0);
        ui.label(
            RichText::new("按当前锚点、偏移与窗口尺寸估算")
                .small()
                .color(theme::TEXT_WEAK),
        );
    });
    ui.add_space(CARD_GAP);

    // 开机自启：进入页面时读取注册表真实状态
    if !state.autostart_loaded {
        state.autostart_enabled = autostart::is_enabled();
        state.autostart_loaded = true;
    }
    widgets::section(ui, "启动", |ui| {
        let mut enabled = state.autostart_enabled;
        if widgets::toggle_row(ui, "开机自启", "以注册表实际状态为准", &mut enabled) {
            match autostart::set_enabled(enabled) {
                Ok(()) => state.autostart_error = None,
                Err(err) => {
                    log::warn!("设置开机自启失败：{err}");
                    state.autostart_error = Some(format!("设置开机自启失败：{err}"));
                }
            }
            // 无论成功与否都以注册表为准刷新显示
            state.autostart_enabled = autostart::is_enabled();
        }
        if let Some(error) = &state.autostart_error {
            ui.label(RichText::new(error).color(ui.visuals().error_fg_color));
        }
    });

    ui.add_space(CARD_GAP);
    widgets::section(ui, "日志", |ui| {
        let mut enabled = config.log.enabled;
        if widgets::toggle_row(ui, "启用日志", "关闭后不再创建与写入日志文件", &mut enabled)
        {
            config.log.enabled = enabled;
            logging::reconfigure(&config.log);
            *dirty = true;
        }

        let mut level_index = LOG_LEVELS
            .iter()
            .position(|level| *level == config.log.level)
            .unwrap_or(2);
        let mut level_changed = false;
        widgets::labeled_row(
            ui,
            "日志级别",
            "低于该级别的日志不写入",
            |ui| {
                level_changed =
                    widgets::chip_dropdown(ui, "log_level", &mut level_index, &LOG_LEVELS);
            },
        );
        if level_changed {
            config.log.level = LOG_LEVELS[level_index].to_string();
            logging::reconfigure(&config.log);
            *dirty = true;
        }

        let mut days = config.log.retention_days as i32;
        let mut days_changed = false;
        widgets::labeled_row(
            ui,
            "保留天数",
            "启动时清理超过该天数的日志",
            |ui| {
                days_changed = widgets::number_field(ui, "log_days", &mut days, 1, 365, 1);
            },
        );
        if days_changed {
            config.log.retention_days = days.clamp(1, 365) as u32;
            logging::reconfigure(&config.log);
            *dirty = true;
        }
    });

    ui.add_space(CARD_GAP);
    widgets::section(ui, "临时数据", |ui| {
        for (kind, name) in HISTORY_KINDS {
            let count = history.seen_count(kind);
            let bytes = history.file_bytes(kind);
            widgets::labeled_row(ui, name, "", |ui| {
                ui.label(format!("{count} 条 · {}", format_bytes(bytes)));
            });
        }

        ui.add_space(8.0);
        if widgets::secondary_button(ui, "立即清理") {
            let notice = clear_history(history);
            log::info!("{notice}");
            state.set_notice(notice);
        }
        if let Some(notice) = &state.notice {
            ui.add_space(2.0);
            ui.label(RichText::new(notice).small().color(theme::TEXT_WEAK));
        }
    });

    ui.add_space(CARD_GAP);
    widgets::section(ui, "清理策略", |ui| {
        let mut mode_index = usize::from(config.temp.cleanup_mode == "size");
        let mut mode_changed = false;
        widgets::labeled_row(
            ui,
            "清理模式",
            "按项数或按记录文件大小",
            |ui| {
                mode_changed =
                    widgets::chip_dropdown(ui, "temp_mode", &mut mode_index, &CLEANUP_MODES);
            },
        );
        if mode_changed {
            config.temp.cleanup_mode = if mode_index == 1 { "size" } else { "count" }.to_string();
            *dirty = true;
        }

        let mut unit_index = usize::from(config.temp.size_unit.eq_ignore_ascii_case("GB"));
        let mut unit_changed = false;
        widgets::labeled_row(
            ui,
            "大小单位",
            "按文件大小清理时的单位",
            |ui| {
                unit_changed =
                    widgets::chip_dropdown(ui, "temp_unit", &mut unit_index, &SIZE_UNITS);
            },
        );
        if unit_changed {
            config.temp.size_unit = SIZE_UNITS[unit_index].to_string();
            *dirty = true;
        }

        let mut article = config.temp.article_limit as i32;
        let mut article_changed = false;
        widgets::labeled_row(
            ui,
            "一文上限",
            "超过上限后按处理方式清理",
            |ui| {
                article_changed =
                    widgets::number_field(ui, "temp_article", &mut article, 1, 10_000_000, 100);
            },
        );
        if article_changed {
            config.temp.article_limit = article.clamp(1, 10_000_000) as u32;
            *dirty = true;
        }

        let mut hitokoto = config.temp.hitokoto_limit as i32;
        let mut hitokoto_changed = false;
        widgets::labeled_row(
            ui,
            "一言上限",
            "超过上限后按处理方式清理",
            |ui| {
                hitokoto_changed =
                    widgets::number_field(ui, "temp_hitokoto", &mut hitokoto, 1, 10_000_000, 100);
            },
        );
        if hitokoto_changed {
            config.temp.hitokoto_limit = hitokoto.clamp(1, 10_000_000) as u32;
            *dirty = true;
        }

        let mut trim_index = usize::from(config.temp.trim_mode == "oldest");
        let mut trim_changed = false;
        widgets::labeled_row(
            ui,
            "达到上限后",
            "清空全部或删除最早的记录",
            |ui| {
                trim_changed =
                    widgets::chip_dropdown(ui, "temp_trim", &mut trim_index, &TRIM_MODES);
            },
        );
        if trim_changed {
            config.temp.trim_mode = if trim_index == 1 { "oldest" } else { "clear" }.to_string();
            *dirty = true;
        }

        let mut trim_count = config.temp.trim_count as i32;
        let mut count_changed = false;
        widgets::labeled_row(
            ui,
            "删除数量",
            "删除最早多少项（仅删除模式）",
            |ui| {
                count_changed =
                    widgets::number_field(ui, "temp_trim_count", &mut trim_count, 1, 100_000, 10);
            },
        );
        if count_changed {
            config.temp.trim_count = trim_count.clamp(1, 100_000) as u32;
            *dirty = true;
        }
    });

    ui.add_space(CARD_GAP);
    widgets::section(ui, "目录", |ui| {
        ui.horizontal(|ui| {
            if widgets::secondary_button(ui, "打开 data 目录") {
                open_dir(&paths.data_dir());
            }
            if widgets::secondary_button(ui, "打开 temp 目录") {
                open_dir(&paths.temp_dir());
            }
            if widgets::secondary_button(ui, "打开 log 目录") {
                open_dir(&paths.log_dir());
            }
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            inline_icon(ui, Icon::Folder, theme::TEXT_WEAK);
            ui.label(
                RichText::new(format!("程序根目录：{}", paths.root().display()))
                    .small()
                    .color(theme::TEXT_WEAK),
            );
        });
    });
}

/// 模块配置页。
fn module_page(ui: &mut Ui, state: &mut ManagerState, env: &mut PageEnv<'_>, index: usize) {
    let PageEnv {
        paths,
        config,
        history,
        http,
        fonts,
        modules,
        dirty,
        visible,
    } = env;
    let paths: &Paths = paths;
    let http: &HttpClient = http;
    let fonts: &FontService = fonts;
    let visible: bool = *visible;
    let config: &mut AppConfig = config;
    let history: &mut History = history;
    let dirty: &mut bool = dirty;
    let modules: &mut [Box<dyn Module>] = modules;

    let Some(module) = modules.get_mut(index) else {
        widgets::page_header(ui, "模块不存在", "该模块未注册或已被移除");
        return;
    };
    let module_id = module.id();

    // 标题 + 描述在左，启用开关在右
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            widgets::page_header(ui, module.name(), module.description());
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let mut enabled = module_enabled(config, module_id);
            if widgets::switch(ui, &mut enabled) {
                state.pending_toggle = Some((index, enabled));
            }
            ui.label(RichText::new("启用").color(theme::TEXT));
        });
    });
    ui.add_space(HEADER_GAP);

    if module.has_window() {
        ui.horizontal(|ui| {
            if widgets::secondary_button(ui, "打开窗口") {
                let mut module_ctx = ModuleCtx {
                    paths,
                    history: &mut *history,
                    http,
                    fonts,
                    egui_ctx: ui.ctx().clone(),
                    config: &mut *config,
                    dirty: &mut *dirty,
                    now: chrono::Local::now(),
                    manager_visible: visible,
                };
                module.open_window(&mut module_ctx);
            }
            ui.label(
                RichText::new("该模块拥有独立窗口，启用后才会随程序运行")
                    .small()
                    .color(theme::TEXT_WEAK),
            );
        });
        ui.add_space(CARD_GAP);
    }

    widgets::section(ui, "模块设置", |ui| {
        let mut module_ctx = ModuleCtx {
            paths,
            history: &mut *history,
            http,
            fonts,
            egui_ctx: ui.ctx().clone(),
            config: &mut *config,
            dirty: &mut *dirty,
            now: chrono::Local::now(),
            manager_visible: visible,
        };
        module.settings_ui(ui, &mut module_ctx);
    });
}

/// 关于页。
fn about_page(ui: &mut Ui, state: &mut ManagerState, env: &mut PageEnv<'_>) {
    let PageEnv { config, dirty, .. } = env;
    let config: &mut AppConfig = config;
    let dirty: &mut bool = dirty;

    widgets::page_header(ui, "关于", "倒计时、一言、一文、网络小新闻与班级工具");
    ui.add_space(HEADER_GAP);

    widgets::section(ui, "程序信息", |ui| {
        widgets::labeled_row(ui, "名称", "", |ui| {
            ui.label("ClassTools");
        });
        widgets::labeled_row(ui, "版本", "", |ui| {
            ui.label(VERSION);
        });
        widgets::labeled_row(ui, "仓库", "", |ui| {
            inline_icon(ui, Icon::Link, theme::TEXT_WEAK);
            ui.hyperlink_to(REPOSITORY, REPOSITORY);
        });
        widgets::labeled_row(ui, "许可", "", |ui| {
            ui.label("MIT License");
        });
    });

    ui.add_space(CARD_GAP);
    widgets::section(ui, "更新", |ui| {
        let mut enabled = config.update.mirror_enabled;
        if widgets::toggle_row(ui, "使用镜像线路", "下载更新时优先走镜像前缀", &mut enabled)
        {
            config.update.mirror_enabled = enabled;
            *dirty = true;
        }

        // 修改即写入配置（由 App 节流落盘）
        let mut prefix = config.update.mirror_prefix.clone();
        let changed =
            widgets::labeled_row(ui, "镜像前缀", "留空则始终直连 GitHub", |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut prefix)
                        .desired_width(MIRROR_FIELD_WIDTH)
                        .margin(Margin::symmetric(FIELD_PADDING_X, FIELD_PADDING_Y))
                        .hint_text("https://gh-proxy.com/"),
                )
                .changed()
            });
        if changed {
            config.update.mirror_prefix = prefix;
            *dirty = true;
        }

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if widgets::primary_button(ui, "检查更新") {
                state.request_update();
            }
            ui.label(
                RichText::new("检查 GitHub 最新版本，下载 zip 后可自动安装并重启")
                    .small()
                    .color(theme::TEXT_WEAK),
            );
        });
        if let Some(notice) = &state.notice {
            ui.add_space(2.0);
            ui.label(RichText::new(notice).small().color(theme::TEXT_WEAK));
        }
    });

    ui.add_space(CARD_GAP);
    widgets::section(ui, "退出", |ui| {
        ui.label(
            RichText::new("关闭窗口只会把管理器最小化到托盘，程序仍在后台运行；需要彻底退出请使用下面的按钮或托盘菜单「退出」。")
                .small()
                .color(theme::TEXT_WEAK),
        );
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if widgets::danger_button(ui, "退出程序") {
                log::info!("关于页请求退出程序");
                state.request_exit();
            }
            ui.label(
                RichText::new("保存配置后立即退出")
                    .small()
                    .color(theme::TEXT_WEAK),
            );
        });
    });
}

/// 导航栏背景。
fn nav_frame() -> egui::Frame {
    egui::Frame::NONE
        .fill(theme::BACKGROUND)
        .inner_margin(Margin::symmetric(NAV_PADDING_X, NAV_PADDING_Y))
}

/// 右侧内容区背景与内边距。
fn content_frame() -> egui::Frame {
    egui::Frame::NONE
        .fill(theme::BACKGROUND)
        .inner_margin(Margin::symmetric(CONTENT_PADDING_X, CONTENT_PADDING_Y))
}

/// 清理全部临时记录，返回结果提示。
fn clear_history(history: &History) -> String {
    let mut cleared = 0usize;
    let mut errors: Vec<String> = Vec::new();
    for kind in HistoryKind::ALL {
        if !history.path_of(kind).is_file() {
            continue;
        }
        match history.clear(kind) {
            Ok(()) => cleared += 1,
            Err(err) => errors.push(err.to_string()),
        }
    }

    if !errors.is_empty() {
        return format!("部分记录清理失败：{}", errors.join("；"));
    }
    if cleared == 0 {
        "没有需要清理的记录".to_string()
    } else {
        format!("已清理 {cleared} 类临时记录")
    }
}

/// 用资源管理器打开目录（不存在时先创建）。
fn open_dir(dir: &std::path::Path) {
    if let Err(err) = std::fs::create_dir_all(dir) {
        log::warn!("创建目录 {} 失败：{err}", dir.display());
        return;
    }
    match std::process::Command::new("explorer").arg(dir).spawn() {
        Ok(_) => log::info!("已打开目录 {}", dir.display()),
        Err(err) => log::warn!("打开目录 {} 失败：{err}", dir.display()),
    }
}

/// 记录大小的可读文本。
fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    let value = bytes as f64;
    if value >= MB {
        format!("{:.1} MB", value / MB)
    } else if value >= KB {
        format!("{:.1} KB", value / KB)
    } else {
        format!("{bytes} B")
    }
}

/// 导航栏宽度。
const NAV_WIDTH: f32 = 200.0;
/// 导航栏水平内边距。
const NAV_PADDING_X: i8 = 12;
/// 导航栏垂直内边距。
const NAV_PADDING_Y: i8 = 16;
/// 导航项高度。
const NAV_ITEM_HEIGHT: f32 = 36.0;
/// 导航项胶囊左右缩进（左侧留出指示条位置）。
const NAV_PILL_INSET_X: f32 = 8.0;
/// 导航项胶囊圆角。
const NAV_PILL_RADIUS: u8 = 9;
/// 选中项左侧指示条宽度。
const NAV_INDICATOR_WIDTH: f32 = 3.0;
/// 选中项左侧指示条高度。
const NAV_INDICATOR_HEIGHT: f32 = 18.0;
/// 导航图标中心与胶囊左边缘的距离。
const NAV_ICON_INSET: f32 = 18.0;
/// 导航图标边长。
const NAV_ICON_SIZE: f32 = 16.0;
/// 导航图标与文字之间的间距。
const NAV_TEXT_GAP: f32 = 10.0;
/// 导航项文字字号。
const NAV_TEXT_SIZE: f32 = 14.0;
/// 导航项悬停过渡时长（秒）。
const NAV_HOVER_ANIMATION: f32 = 0.12;
/// 分组标签缩进（与导航图标左缘对齐）。
const NAV_GROUP_INDENT: f32 = 18.0;
/// 分组标签高度。
const GROUP_LABEL_HEIGHT: f32 = 22.0;
/// 分组标签字号。
const GROUP_LABEL_SIZE: f32 = 11.0;
/// 品牌区应用名字号。
const BRAND_SIZE: f32 = 18.0;
/// 版本徽标圆角。
const BADGE_RADIUS: u8 = 6;
/// 版本徽标水平内边距。
const BADGE_PADDING_X: i8 = 6;
/// 版本徽标垂直内边距。
const BADGE_PADDING_Y: i8 = 2;
/// 版本徽标字号。
const BADGE_TEXT_SIZE: f32 = 10.0;
/// 右侧内容区水平内边距。
const CONTENT_PADDING_X: i8 = 24;
/// 右侧内容区垂直内边距。
const CONTENT_PADDING_Y: i8 = 20;
/// 页面标题区与正文之间的间距。
const HEADER_GAP: f32 = 14.0;
/// 卡片之间的间距。
const CARD_GAP: f32 = 12.0;
/// 镜像前缀输入框宽度。
const MIRROR_FIELD_WIDTH: f32 = 260.0;
/// 文本输入框水平内边距。
const FIELD_PADDING_X: i8 = 8;
/// 文本输入框垂直内边距。
const FIELD_PADDING_Y: i8 = 5;
/// 行内小图标边长（目录、仓库等信息行）。
const INLINE_ICON_SIZE: f32 = 14.0;
/// 导航栏 id。
const NAV_ID: &str = "classtools_nav";
/// 日志级别选项。
const LOG_LEVELS: [&str; 4] = ["error", "warn", "info", "debug"];
/// 临时数据清理模式。
const CLEANUP_MODES: [&str; 2] = ["按项数", "按文件大小"];
/// 临时数据大小单位。
const SIZE_UNITS: [&str; 2] = ["MB", "GB"];
/// 达到上限后的处理方式。
const TRIM_MODES: [&str; 2] = ["清空全部", "删除最早"];
/// 临时记录分类。
const HISTORY_KINDS: [(HistoryKind, &str); 3] = [
    (HistoryKind::LocalHitokoto, "一言（本地）"),
    (HistoryKind::NetworkHitokoto, "一言（网络）"),
    (HistoryKind::Article, "一文"),
];
/// 项目仓库地址（与自动更新使用同一来源）。
const REPOSITORY: &str = REPOSITORY_URL;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_bytes_uses_readable_units() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(1023), "1023 B");
        assert_eq!(format_bytes(2048), "2.0 KB");
        assert_eq!(format_bytes(3 * 1024 * 1024), "3.0 MB");
    }

    #[test]
    fn nav_items_map_to_pages() {
        let modules = crate::modules::registry::create_modules();
        let names: Vec<&str> = modules.iter().map(|module| module.name()).collect();
        assert_eq!(names, ["倒计时", "一文", "网络小新闻", "班级工具"]);
        assert_eq!(Page::Module(0), Page::Module(0));
        assert_ne!(Page::Module(0), Page::Overview);
    }

    /// 渲染所有页面，确保页面代码不 panic（界面本身不做像素级断言）。
    #[test]
    fn renders_every_page_without_panic() {
        let root = std::env::temp_dir().join(format!("classtools-manager-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("创建测试目录");
        let paths = Paths::at(root);
        paths.ensure_all().expect("创建运行目录");

        let mut config = AppConfig::default();
        let mut history = History::new(paths.clone());
        let http = HttpClient::new("test");
        let fonts = FontService::new(&paths);
        let mut modules = crate::modules::registry::create_modules();
        let mut dirty = false;
        let ctx = egui::Context::default();

        let pages = [
            Page::Overview,
            Page::Module(0),
            Page::Module(1),
            Page::Module(2),
            Page::Module(3),
            Page::About,
        ];

        for page in pages {
            let mut state = ManagerState {
                page,
                last_page: page,
                ..ManagerState::default()
            };
            let mut manager_ctx = ManagerContext {
                state: &mut state,
                paths: &paths,
                config: &mut config,
                history: &mut history,
                http: &http,
                fonts: &fonts,
                modules: &mut modules,
                dirty: &mut dirty,
                visible: true,
            };
            let mut rendered = false;
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                show(ctx, &mut manager_ctx);
                rendered = true;
            });
            assert!(rendered, "页面 {page:?} 未完成绘制");
        }
    }
}
