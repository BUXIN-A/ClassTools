//! eframe 应用：管理器窗口、模块调度、托盘与单实例联动。
//!
//! 生命周期要点：
//! 1. 构造时创建模块、按配置启动已启用模块、创建托盘图标，并把管理器收进托盘；
//! 2. 每帧轮询单实例唤醒与托盘事件，处理窗口关闭（收进托盘），
//!    节流保存配置，驱动已启用模块的 `tick`，管理器可见时绘制管理器；
//! 3. 退出（托盘菜单或关于页按钮）时保存配置、落盘日志、释放托盘后立即结束进程。

use std::time::{Duration, Instant};

use chrono::Local;
use egui::{Color32, Context};
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::core::config::AppConfig;
use crate::core::fonts::FontService;
use crate::core::history::History;
use crate::core::http::HttpClient;
use crate::core::module::{Module, ModuleCtx, module_enabled, set_module_enabled};
use crate::core::paths::Paths;
use crate::core::single_instance::SingleInstance;
use crate::core::theme;
use crate::modules::registry;
use crate::ui::manager::{self, ManagerContext, ManagerState};
use crate::ui::update::{self as update_ui, UpdateAction, UpdateState};

/// 配置保存节流间隔。
const SAVE_INTERVAL: Duration = Duration::from_millis(300);
/// 托盘与单实例轮询间隔。
///
/// 管理器默认收在托盘里，这个间隔决定托盘点击与单实例唤醒的最长延迟；
/// 200ms 在观感上仍是“立即响应”，同时把空闲时的全量重绘次数降为原来的一半。
const POLL_INTERVAL: Duration = Duration::from_millis(200);
/// 临时数据清理策略的检查间隔。
///
/// 记录在每次取用内容时写入，若每帧都按项数/大小扫描文件会带来无谓 IO；
/// 这里每 5 分钟按配置检查一次，超限后立即清理。
const HISTORY_CLEANUP_INTERVAL: Duration = Duration::from_secs(300);
/// 托盘菜单：打开管理器。
const MENU_OPEN: &str = "classtools.open";
/// 托盘菜单：退出。
const MENU_EXIT: &str = "classtools.exit";

/// 管理器应用。
pub struct ClassToolsApp {
    /// 路径服务。
    paths: Paths,
    /// 应用配置。
    config: AppConfig,
    /// 历史（已看）记录服务。
    history: History,
    /// 字体服务。
    fonts: FontService,
    /// 网络客户端。
    http: HttpClient,
    /// 全部模块（注册顺序）。
    modules: Vec<Box<dyn Module>>,
    /// 各模块是否已启动（与 `modules` 同索引）。
    running: Vec<bool>,
    /// 单实例句柄，Drop 时释放。
    instance: SingleInstance,
    /// 托盘图标，退出前释放。
    tray: Option<TrayHandle>,
    /// 管理器界面状态。
    manager_state: ManagerState,
    /// 更新窗口状态（下载进度等跨帧保留）。
    update_state: UpdateState,
    /// 管理器窗口是否可见。
    manager_visible: bool,
    /// 配置是否需要保存。
    dirty: bool,
    /// 上次保存时间。
    last_save: Instant,
    /// 上次临时数据清理检查时间。
    last_history_cleanup: Instant,
    /// 是否已请求退出。
    quit_requested: bool,
    /// 当前已注入的命名字体族（用于检测变化后重建字体定义）。
    named_fonts: Vec<(String, String)>,
}

/// 托盘图标句柄（内部持有菜单，Drop 时移除图标）。
struct TrayHandle {
    _icon: TrayIcon,
}

impl ClassToolsApp {
    /// 创建应用实例并启动已启用的模块、创建托盘。
    pub fn new(
        paths: Paths,
        config: AppConfig,
        fonts: FontService,
        http: HttpClient,
        instance: SingleInstance,
        egui_ctx: Context,
        icon: &egui::IconData,
    ) -> Self {
        let history = History::new(paths.clone());
        let modules = registry::create_modules();
        let running = vec![false; modules.len()];
        let tray = create_tray(icon);

        let mut app = Self {
            paths,
            config,
            history,
            fonts,
            http,
            modules,
            running,
            instance,
            tray,
            manager_state: ManagerState::default(),
            update_state: UpdateState::default(),
            // 启动时管理器只准备就绪、不显示：用户看到的是托盘图标与已启用的模块窗口
            manager_visible: false,
            dirty: false,
            last_save: Instant::now(),
            last_history_cleanup: Instant::now(),
            quit_requested: false,
            named_fonts: Vec::new(),
        };
        app.start_enabled_modules(&egui_ctx);
        // 启动阶段写入的配置与磁盘一致，无需再保存
        app.dirty = false;
        // 启动阶段先登记各模块的命名字体族（下一帧开始时生效），
        // 保证倒计时等窗口引用的字体族已知，不会因缺族回退
        app.sync_module_fonts(&egui_ctx);
        // 根视口不显示任务栏按钮，最小化即可等同“收进托盘”；
        // 不用 Visible(false)：窗口隐藏后 winit 不再投递重绘消息，主循环会停摆，
        // 托盘与单实例事件都将无法响应。
        egui_ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        // 启动时先按当前配置检查一次临时数据上限，避免上次运行遗留超限记录
        if let Err(err) = app.history.apply_policy(&app.config.temp) {
            log::warn!("启动时临时数据清理失败：{err}");
        }
        log::info!("管理器已就绪（已收进托盘，左键托盘图标打开）");
        app
    }

    /// 按配置启动已启用的模块。
    fn start_enabled_modules(&mut self, ctx: &Context) {
        for index in 0..self.modules.len() {
            let id = self.modules[index].id();
            if module_enabled(&self.config, id) {
                self.apply_toggle(ctx, index, true);
            }
        }
    }

    /// 启用/停用模块：调用 `start`/`stop`，并把状态写回配置。
    fn apply_toggle(&mut self, ctx: &Context, index: usize, enabled: bool) {
        let Some(module_id) = self.modules.get(index).map(|module| module.id()) else {
            return;
        };
        let was_running = self.running.get(index).copied().unwrap_or(false);

        if enabled != was_running {
            {
                let Self {
                    paths,
                    config,
                    history,
                    http,
                    fonts,
                    modules,
                    dirty,
                    manager_visible,
                    ..
                } = self;
                if let Some(module) = modules.get_mut(index) {
                    let mut module_ctx = ModuleCtx {
                        paths: &*paths,
                        history: &mut *history,
                        http: &*http,
                        fonts: &*fonts,
                        egui_ctx: ctx.clone(),
                        config: &mut *config,
                        dirty: &mut *dirty,
                        now: Local::now(),
                        manager_visible: *manager_visible,
                    };
                    if enabled {
                        log::info!("启用模块 {module_id}");
                        module.start(&mut module_ctx);
                    } else {
                        log::info!("停用模块 {module_id}");
                        module.stop(&mut module_ctx);
                    }
                }
            }
            if let Some(flag) = self.running.get_mut(index) {
                *flag = enabled;
            }
        }

        set_module_enabled(&mut self.config, module_id, enabled);
        self.dirty = true;
    }

    /// 每帧驱动已启用模块。
    fn tick_modules(&mut self, ctx: &Context) {
        let Self {
            paths,
            config,
            history,
            http,
            fonts,
            modules,
            running,
            dirty,
            manager_visible,
            ..
        } = self;
        let now = Local::now();

        for (module, running) in modules.iter_mut().zip(running.iter()) {
            if !*running {
                continue;
            }
            let mut module_ctx = ModuleCtx {
                paths: &*paths,
                history: &mut *history,
                http: &*http,
                fonts: &*fonts,
                egui_ctx: ctx.clone(),
                config: &mut *config,
                dirty: &mut *dirty,
                now,
                manager_visible: *manager_visible,
            };
            module.tick(&mut module_ctx);
        }
    }

    /// 聚合各模块的命名字体族；变化时重建 egui 字体定义。
    ///
    /// 命名字体让倒计时、一言、一文等窗口各自使用配置字体而不影响管理器默认字体；
    /// 字体配置修改后下一帧即生效。
    fn sync_module_fonts(&mut self, ctx: &Context) {
        let mut named: Vec<(String, String)> = Vec::new();
        for module in &self.modules {
            named.extend(module.named_fonts());
        }
        named.sort();
        named.dedup();

        if named == self.named_fonts {
            return;
        }
        let definitions = self.fonts.build_font_definitions_named(&named);
        ctx.set_fonts(definitions);
        log::debug!("已注入 {} 个命名字体族", named.len());
        self.named_fonts = named;
        ctx.request_repaint();
    }

    /// 显示并把管理器窗口置前。
    fn show_manager(&mut self, ctx: &Context) {
        self.manager_visible = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        ctx.request_repaint();
    }

    /// 收进托盘：最小化窗口并停止绘制。
    ///
    /// 这里不用 `Visible(false)`：窗口不可见后 winit 不再投递重绘消息，
    /// 主循环会停摆，托盘菜单与单实例唤醒都将无法响应。根视口不显示任务栏
    /// 按钮，因此最小化后从用户角度看等同收进托盘。
    fn hide_manager(&mut self, ctx: &Context) {
        self.manager_visible = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
    }

    /// 处理窗口关闭请求：无退出请求时收进托盘。
    fn handle_close_request(&mut self, ctx: &Context) {
        if !ctx.input(|input| input.viewport().close_requested()) {
            return;
        }
        if self.quit_requested {
            return;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        self.hide_manager(ctx);
        log::info!("管理器窗口已收进托盘");
    }

    /// 轮询单实例唤醒事件。
    fn poll_instance(&mut self, ctx: &Context) {
        if self.instance.poll_activate() {
            log::info!("收到单实例唤醒请求，显示管理器");
            self.show_manager(ctx);
        }
    }

    /// 轮询托盘图标与菜单事件。
    fn poll_tray(&mut self, ctx: &Context) {
        while let Ok(event) = MenuEvent::receiver().try_recv() {
            match event.id.0.as_str() {
                MENU_OPEN => self.show_manager(ctx),
                MENU_EXIT => self.quit(),
                other => log::debug!("忽略未知托盘菜单事件：{other}"),
            }
        }

        while let Ok(event) = TrayIconEvent::receiver().try_recv() {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                self.show_manager(ctx);
            }
        }
    }

    /// 退出：保存配置与日志后立即结束进程。
    ///
    /// 这里刻意不调用 [`Self::stop_all_modules`]，也不走 eframe 的正常收尾：
    /// 模块的 `stop` 会等待网络线程（新闻、一言请求最长 10 秒）退出，
    /// 用户点“退出”后窗口迟迟不消失，再次点击又回到同一路径，观感上就是“退不掉”。
    /// 配置写入是原子的、托盘图标在此释放，进程结束由系统回收其余资源；
    /// 各模块的临时数据都是即时写入的，不需要额外的退出钩子。
    fn quit(&mut self) {
        if self.quit_requested {
            return;
        }
        self.quit_requested = true;
        log::info!("收到退出请求，保存配置后立即退出");
        self.save_config();
        // 先移除托盘图标，避免进程结束后任务栏残留“幽灵”图标
        self.tray = None;
        log::logger().flush();
        std::process::exit(0);
    }

    /// 安装更新：保存配置后直接结束进程。
    ///
    /// 辅助脚本已经在等待本进程退出（最多 30 秒），因此与 [`Self::quit`] 一样走快速路径，
    /// 但只要保证配置与日志已落盘、托盘已释放即可。
    fn quit_for_install(&mut self) {
        if self.quit_requested {
            return;
        }
        self.quit_requested = true;
        log::info!("更新已就绪，保存配置后退出，以便辅助脚本替换文件");
        self.save_config();
        self.tray = None;
        log::logger().flush();
        std::process::exit(0);
    }

    /// 配置有变化时按固定间隔保存。
    fn maybe_save(&mut self) {
        if !self.dirty || self.last_save.elapsed() < SAVE_INTERVAL {
            return;
        }
        self.save_config();
    }

    /// 按配置定期执行临时数据清理策略（项数/大小上限）。
    fn maintain_history(&mut self) {
        if self.last_history_cleanup.elapsed() < HISTORY_CLEANUP_INTERVAL {
            return;
        }
        self.last_history_cleanup = Instant::now();
        match self.history.apply_policy(&self.config.temp) {
            Ok(()) => log::debug!("临时数据清理策略已检查"),
            Err(err) => log::warn!("临时数据清理失败：{err}"),
        }
    }

    /// 立即保存配置。
    fn save_config(&mut self) {
        self.last_save = Instant::now();
        match self.config.save(&self.paths) {
            Ok(()) => {
                self.dirty = false;
                log::debug!("配置已保存");
            }
            Err(err) => {
                // 保存失败不再反复重试，避免日志刷屏
                self.dirty = false;
                log::warn!("保存配置失败：{err}");
            }
        }
    }
}

impl eframe::App for ClassToolsApp {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.poll_instance(ctx);
        self.poll_tray(ctx);
        self.handle_close_request(ctx);

        self.tick_modules(ctx);
        self.sync_module_fonts(ctx);

        if self.manager_visible {
            let mut manager_ctx = ManagerContext {
                state: &mut self.manager_state,
                paths: &self.paths,
                config: &mut self.config,
                history: &mut self.history,
                http: &self.http,
                fonts: &self.fonts,
                modules: &mut self.modules,
                dirty: &mut self.dirty,
                visible: self.manager_visible,
            };
            manager::show(ctx, &mut manager_ctx);
        }

        if let Some((index, enabled)) = self.manager_state.take_toggle() {
            self.apply_toggle(ctx, index, enabled);
        }

        // 关于页请求退出程序（托盘菜单之外的第二入口）
        if self.manager_state.take_exit_request() {
            self.quit();
        }

        // 关于页请求打开更新窗口
        if self.manager_state.take_update_request() {
            self.update_state.open();
            log::info!("打开更新窗口");
            ctx.request_repaint();
        }

        // 更新窗口拥有独立视口：即使管理器收进托盘也必须每帧驱动，
        // 否则无法刷新下载进度，视口也会被回收
        if self.update_state.is_visible() {
            let action = {
                let Self {
                    update_state,
                    config,
                    http,
                    ..
                } = self;
                update_ui::show(ctx, update_state, &config.update, http)
            };
            if matches!(action, UpdateAction::Exit) {
                self.quit_for_install();
            }
        }

        self.maybe_save();
        self.maintain_history();
        // 隐藏到托盘后仍需定期唤醒以处理托盘与实例事件
        ctx.request_repaint_after(POLL_INTERVAL);
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        // alpha 为 0：根窗口背景由面板绘制，同时让模块的透明视口真正透出桌面
        let background = theme::BACKGROUND;
        Color32::from_rgba_unmultiplied(background.r(), background.g(), background.b(), 0)
            .to_normalized_gamma_f32()
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_config();
        log::info!("ClassTools 已退出");
    }
}

/// 创建托盘图标与右键菜单（左键打开管理器）。
fn create_tray(icon: &egui::IconData) -> Option<TrayHandle> {
    let tray_icon = match tray_icon::Icon::from_rgba(icon.rgba.clone(), icon.width, icon.height) {
        Ok(icon) => icon,
        Err(err) => {
            log::warn!("托盘图标数据非法：{err}");
            return None;
        }
    };

    let menu = Menu::new();
    let open = MenuItem::with_id(MENU_OPEN, "打开管理器", true, None);
    let exit = MenuItem::with_id(MENU_EXIT, "退出", true, None);
    if let Err(err) = menu.append_items(&[&open, &exit]) {
        log::warn!("创建托盘菜单失败：{err}");
        return None;
    }

    match TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("ClassTools - 程序在托盘继续运行，左键打开管理器，右键退出")
        .with_icon(tray_icon)
        .with_menu_on_left_click(false)
        .build()
    {
        Ok(icon) => {
            log::info!("托盘图标已创建");
            Some(TrayHandle { _icon: icon })
        }
        Err(err) => {
            log::warn!("创建托盘图标失败：{err}");
            None
        }
    }
}
