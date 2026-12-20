//! ClassTools 入口：路径 → 配置 → 日志 → 旧数据迁移 → 崩溃钩子 → 单实例 → 字体 → 网络 → 管理器。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod core;
mod modules;
mod ui;

use app::ClassToolsApp;
use core::fonts::FontService;
use core::http::HttpClient;
use core::paths::Paths;
use core::{VERSION, config::AppConfig, crash, logging, single_instance, theme};

fn main() -> eframe::Result<()> {
    // 0. 渲染后端：默认走 DX12。
    //    wgpu 自动挑选后端时 Vulkan 优先级更高，而 Vulkan 后端在 Windows 上会把
    //    DXGI 的合成呈现模式当成未知值逐帧告警（Unrecognized present mode），
    //    且其 surface 不提供带 alpha 的 CompositeAlphaMode，透明浮窗只能拿到
    //    不透明合成；DX12 后端两者都正常，因此这里默认强制 DX12。
    //    用户显式设置 WGPU_BACKEND 时不覆盖，保留排查驱动问题时手动切换的可能。
    if std::env::var_os("WGPU_BACKEND").is_none() {
        // SAFETY: 此处是程序入口的第一步，还没有创建线程、日志、字体或图形上下文，
        // 因而不存在其他线程并发读写环境变量（C 运行时环境表）的可能。
        unsafe { std::env::set_var("WGPU_BACKEND", "dx12") };
    }

    // 1. 路径：探测便携/回退，并创建运行期目录
    let paths = Paths::init();
    let ensure_result = paths.ensure_all();

    // 2. 配置：读取、迁移、损坏回退
    let (config, warnings) = AppConfig::load(&paths);

    // 3. 日志：创建本次运行日志并安装全局 logger
    let log_result = logging::init(&paths, &config.log);
    if let Err(err) = ensure_result {
        log::warn!("创建运行目录失败：{err}");
    }
    if let Err(err) = log_result {
        // 日志不可用时不阻断启动
        eprintln!("日志初始化失败：{err}");
    }
    for warning in &warnings {
        log::warn!("{warning}");
    }
    log::info!(
        "启动 ClassTools {}，根目录 {}",
        VERSION,
        paths.root().display()
    );
    // 渲染后端记录一条：透明视口依赖 DX12 的合成 alpha，出问题时便于确认实际后端。
    log::info!(
        "wgpu 后端：{}（可用环境变量 WGPU_BACKEND 覆盖）",
        std::env::var("WGPU_BACKEND").unwrap_or_else(|_| "自动".to_string())
    );

    // 3.1 旧版数据迁移：把旧目录中的文章/一言/字体/临时记录复制到新结构。
    //     只复制不移动，失败只记日志；标记已存在时不做任何扫描。
    let migration = core::migrate::migrate_legacy_data(&paths);
    if migration.ran {
        log::info!(
            "旧数据迁移完成：复制 {}，跳过 {}",
            migration.copied,
            migration.skipped
        );
        for warning in &migration.warnings {
            log::warn!("{warning}");
        }
    }

    // 4. 崩溃钩子：报告写入 log\crash_*.log 并弹窗
    crash::install_panic_hook(paths.clone(), VERSION);

    // 5. 单实例：已有实例时通知其唤醒并退出
    let Some(instance) = single_instance::acquire() else {
        log::info!("检测到已运行的实例，已通知其显示窗口，本进程退出");
        return Ok(());
    };

    // 5.1 清理上次更新遗留的 *.old 备份（失败只记日志，不阻塞启动）。
    //     放在单实例之后：另一实例正在更新时不能动它的回滚备份。
    core::update::cleanup_old_files(paths.exe_dir());

    // 6. 字体：系统字体 + data\fonts 本地字体
    let fonts = FontService::new(&paths);
    log::info!("已枚举 {} 个字体族", fonts.families().len());

    // 7. 网络客户端：统一 UA 与超时
    let http = HttpClient::new(VERSION);
    log::info!("网络客户端已创建，UA：ClassTools/{VERSION}");

    // 8. 管理器窗口
    //    不显示任务栏按钮：管理器常驻托盘，关闭窗口即收进托盘（最小化）。
    //    egui 0.32 的 `ViewportBuilder` 没有 minimized 选项，收起动作放在
    //    `ClassToolsApp::new` 的首帧之前下发 `ViewportCommand::Minimized(true)`。
    //    透明：根视口透明后 eframe 才会为各模块浮窗请求带 alpha 的合成模式；
    //    管理器自身由面板铺满背景，视觉上没有差异。
    //    渲染后端固定为 wgpu + DX12（见 main 开头），透明才真正生效。
    let icon = load_icon();
    let options = eframe::NativeOptions {
        // 使用 wgpu（Windows 走 DX12/DXGI）：透明视口通过合成 alpha 实现，
        // 不依赖 GL 配置是否带 alpha 通道，远程桌面/虚拟显卡下也能正确透出桌面。
        renderer: eframe::Renderer::Wgpu,
        viewport: egui::ViewportBuilder::default()
            .with_title("ClassTools 管理器")
            .with_inner_size([900.0, 640.0])
            .with_min_inner_size([760.0, 520.0])
            .with_taskbar(false)
            .with_transparent(true)
            .with_icon(icon.clone()),
        ..Default::default()
    };

    eframe::run_native(
        "ClassTools",
        options,
        Box::new(move |cc| {
            theme::apply(&cc.egui_ctx);
            theme::apply_fonts(&cc.egui_ctx, &fonts);
            Ok(Box::new(ClassToolsApp::new(
                paths,
                config,
                fonts,
                http,
                instance,
                cc.egui_ctx.clone(),
                &icon,
            )))
        }),
    )
}

/// 由 `assets/icon.png` 解码出窗口图标。
fn load_icon() -> egui::IconData {
    const ICON_PNG: &[u8] = include_bytes!("../assets/icon.png");
    match image::load_from_memory(ICON_PNG) {
        Ok(image) => {
            let rgba = image.to_rgba8();
            let (width, height) = rgba.dimensions();
            egui::IconData {
                rgba: rgba.into_raw(),
                width,
                height,
            }
        }
        Err(err) => {
            log::warn!("程序图标解码失败：{err}");
            egui::IconData::default()
        }
    }
}
