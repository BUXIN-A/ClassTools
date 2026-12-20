//! 开机自启：以注册表为唯一事实来源。
//!
//! 启用时向 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 写入值名
//! `ClassTools`，内容为带引号的当前 exe 全路径；停用时删除该值。
//! 状态不写入 `config.json`，避免与注册表实际状态不一致。

use windows_registry::CURRENT_USER;

/// 自启项所在的注册表路径。
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// 自启项的值名。
const VALUE_NAME: &str = "ClassTools";

/// 是否已启用开机自启（读取注册表实际状态）。
pub fn is_enabled() -> bool {
    match CURRENT_USER.open(RUN_KEY) {
        Ok(key) => key
            .get_string(VALUE_NAME)
            .map(|value| !value.trim().is_empty())
            .unwrap_or(false),
        Err(_) => false,
    }
}

/// 启用/停用开机自启。
pub fn set_enabled(enabled: bool) -> anyhow::Result<()> {
    let key = CURRENT_USER.create(RUN_KEY)?;
    if enabled {
        let exe = std::env::current_exe()?;
        let value = format!("\"{}\"", exe.display());
        key.set_string(VALUE_NAME, value.as_str())?;
        log::info!("已写入开机自启项：{VALUE_NAME}");
    } else if is_enabled() {
        key.remove_value(VALUE_NAME)?;
        log::info!("已删除开机自启项：{VALUE_NAME}");
    }
    Ok(())
}
