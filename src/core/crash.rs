//! 崩溃报告：panic 钩子 + 报告文件 + 系统对话框。
//!
//! 报告写入 `log\crash_年-月-日_时-分-秒.log`，不受日志开关影响。
//! 报告只包含程序自身信息（版本、系统、panic 消息与回溯），不包含用户配置内容。

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
use windows::core::PCWSTR;

use super::paths::Paths;
use super::{VERSION, logging};

/// 防止崩溃处理过程中再次 panic 造成递归。
static HANDLING_PANIC: AtomicBool = AtomicBool::new(false);

/// 安装全局 panic 钩子。
///
/// `version` 由调用方传入（通常为 [`crate::core::VERSION`]），
/// 便于后续在构建脚本中注入版本号。
pub fn install_panic_hook(paths: Paths, version: &'static str) {
    std::panic::set_hook(Box::new(move |info| {
        if HANDLING_PANIC.swap(true, Ordering::SeqCst) {
            // 已在处理中：直接返回，避免递归 panic
            return;
        }

        let report = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            write_report(&paths, version, info)
        }));

        if let Ok(path) = report {
            show_dialog(&path);
        }
        std::process::exit(1);
    }));
}

/// 写入崩溃报告文件，返回报告路径。
fn write_report(
    paths: &Paths,
    version: &str,
    info: &std::panic::PanicHookInfo<'_>,
) -> std::path::PathBuf {
    let dir = paths.log_dir();
    let _ = fs::create_dir_all(&dir);
    let file = dir.join(format!(
        "crash_{}.log",
        chrono::Local::now().format("%Y-%m-%d_%H-%M-%S")
    ));

    let location = info
        .location()
        .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()))
        .unwrap_or_else(|| "未知".to_string());
    let log_path = logging::current_log_path()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "（本次运行未启用日志）".to_string());
    let backtrace = std::backtrace::Backtrace::force_capture();

    let content = format!(
        "ClassTools 崩溃报告\n\
         ====================\n\
         生成时间：{}\n\
         程序版本：{}\n\
         操作系统：{}\n\
         panic 消息：{}\n\
         panic 位置：{}\n\
         最近日志：{}\n\
         \n\
         回溯：\n{}\n",
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
        version,
        os_description(),
        panic_message(info),
        location,
        log_path,
        backtrace
    );

    let _ = fs::write(&file, content);
    file
}

/// 读取 panic 负载中的消息文本。
fn panic_message(info: &std::panic::PanicHookInfo<'_>) -> String {
    let payload = info.payload();
    if let Some(text) = payload.downcast_ref::<&str>() {
        return (*text).to_string();
    }
    if let Some(text) = payload.downcast_ref::<String>() {
        return text.clone();
    }
    "（无法读取 panic 内容）".to_string()
}

/// 系统版本描述：优先读取注册表中的产品名与版本号。
fn os_description() -> String {
    let arch = std::env::consts::ARCH;
    let key = windows_registry::LOCAL_MACHINE.open(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
    let Ok(key) = key else {
        return format!("Windows（架构 {arch}）");
    };
    let product = key
        .get_string("ProductName")
        .unwrap_or_else(|_| "Windows".to_string());
    let version = key.get_string("DisplayVersion").unwrap_or_default();
    let build = key
        .get_u32("CurrentBuildNumber")
        .map(|value| value.to_string())
        .or_else(|_| key.get_string("CurrentBuild"))
        .unwrap_or_default();
    format!("{product} {version}（Build {build}，架构 {arch}）").replace("  ", " ")
}

/// 弹出系统对话框告知报告路径。
fn show_dialog(report: &Path) {
    let text = format!(
        "ClassTools 遇到意外错误，程序即将退出。\n\n崩溃报告已保存到：\n{}\n\n可以把这个文件反馈给作者以便定位问题。",
        report.display()
    );
    let title = "ClassTools 运行错误";
    let text_wide = to_wide(&text);
    let title_wide = to_wide(title);

    // SAFETY: 两个指针都指向以 0 结尾的 UTF-16 缓冲区，且在调用期间保持有效；
    // 不传窗口句柄（无父窗口），只显示一个信息框。
    unsafe {
        MessageBoxW(
            None,
            PCWSTR::from_raw(text_wide.as_ptr()),
            PCWSTR::from_raw(title_wide.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}

/// 转为以 0 结尾的 UTF-16。
fn to_wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 版本号常量，供调用方统一使用。
pub const CRASH_VERSION: &str = VERSION;
