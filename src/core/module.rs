//! 模块框架：统一上下文 [`ModuleCtx`] 与模块接口 [`Module`]。
//!
//! 管理器只依赖这里的两个类型：新增模块只需在注册表中追加一项，
//! 管理器窗口会按注册顺序自动生成导航与配置页，无需改动管理器代码。
//!
//! 约定：
//! - 模块自己保存**类型化配置**（结构体加 `#[serde(default)]`），在 `start` 时读取；
//! - `settings_ui` 中修改后调用 [`ModuleCtx::save_module_config`] 写回配置；
//! - 启用/停用由管理器负责，启用时调用 `start`、停用时调用 `stop`，切换后保存配置；
//! - 模块出错（网络失败、数据损坏）只影响自身，必须记录日志而不是 panic。

use chrono::{DateTime, Local};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};

use super::config::AppConfig;
use super::fonts::FontService;
use super::history::History;
use super::http::HttpClient;
use super::paths::Paths;

/// 模块每帧上下文：模块通过它访问路径、配置、历史记录、字体、网络与界面上下文。
pub struct ModuleCtx<'a> {
    /// 路径服务（data / temp / log 目录）。
    pub paths: &'a Paths,
    /// 历史（已看）记录服务。
    pub history: &'a mut History,
    /// 网络客户端。
    pub http: &'a HttpClient,
    /// 字体服务。
    pub fonts: &'a FontService,
    /// 本轮界面上下文，用于请求重绘或提交视口命令。
    pub egui_ctx: egui::Context,
    /// 完整应用配置（模块只读写 `modules.<自己的 id>`）。
    pub config: &'a mut AppConfig,
    /// 是否需要节流保存配置。
    pub dirty: &'a mut bool,
    /// 本轮帧的时间戳，避免同一帧内多次取时钟。
    pub now: DateTime<Local>,
    /// 管理器窗口当前是否可见。
    pub manager_visible: bool,
}

impl<'a> ModuleCtx<'a> {
    /// 读取模块配置；缺失或解析失败时返回默认值并记录警告。
    pub fn module_config<T>(&self, id: &str) -> T
    where
        T: DeserializeOwned + Default,
    {
        match self.config.modules.get(id) {
            Some(value) => match serde_json::from_value(value.clone()) {
                Ok(config) => config,
                Err(err) => {
                    log::warn!("模块配置 {id} 解析失败（{err}），已使用默认值");
                    T::default()
                }
            },
            None => T::default(),
        }
    }

    /// 写回模块配置，并标记配置需要保存。
    pub fn save_module_config<T>(&mut self, id: &str, config: &T)
    where
        T: Serialize,
    {
        self.config.set_module(id, config);
        *self.dirty = true;
    }

    /// 只读访问路径服务。
    pub fn paths(&self) -> &Paths {
        self.paths
    }

    /// 只读访问历史记录服务。
    pub fn history(&self) -> &History {
        self.history
    }

    /// 只读访问网络客户端。
    pub fn http(&self) -> &HttpClient {
        self.http
    }

    /// 只读访问字体服务。
    pub fn fonts(&self) -> &FontService {
        self.fonts
    }

    /// 界面上下文。
    pub fn egui_ctx(&self) -> &egui::Context {
        &self.egui_ctx
    }
}

/// 模块接口：管理器只通过这里驱动模块。
///
/// 除 `id` / `name` / `description` 外都有默认实现，
/// 新增模块只需实现自己关心的回调。
pub trait Module {
    /// 模块 id，同时是配置键 `modules.<id>`。
    fn id(&self) -> &'static str;
    /// 显示名（管理器导航与标题）。
    fn name(&self) -> &'static str;
    /// 一句话说明（模块页副标题）。
    fn description(&self) -> &'static str;

    /// 是否拥有独立窗口；为真时管理器模块页显示“打开窗口”。
    fn has_window(&self) -> bool {
        false
    }

    /// 模块需要的命名字体族：`(族名, 配置字体族)`。
    ///
    /// 管理器会把各模块的返回值聚合后注入 egui 字体定义，模块随后可用
    /// `FontFamily::Name("族名")` 单独设置字体，互不影响管理器默认字体。
    /// 配置字体族为空表示系统默认字体；返回空列表表示不需要命名字体。
    fn named_fonts(&self) -> Vec<(String, String)> {
        Vec::new()
    }

    /// 打开模块窗口（仅 `has_window` 为真时由管理器调用）。
    fn open_window(&mut self, _ctx: &mut ModuleCtx) {}

    /// 启用模块：读取配置、加载数据、创建窗口或启动后台任务。
    fn start(&mut self, _ctx: &mut ModuleCtx) {}

    /// 停用模块：关闭窗口与后台任务，释放资源。
    fn stop(&mut self, _ctx: &mut ModuleCtx) {}

    /// 每帧调用（仅已启用的模块）。
    fn tick(&mut self, _ctx: &mut ModuleCtx) {}

    /// 其他来源（如总览页或导入数据）改动配置后通知模块重新读取。
    fn on_config_changed(&mut self, _ctx: &mut ModuleCtx) {}

    /// 绘制模块设置页内容。
    fn settings_ui(&mut self, _ui: &mut egui::Ui, _ctx: &mut ModuleCtx) {}
}

/// 读取模块启用状态（缺失或类型不符时视为停用）。
pub fn module_enabled(config: &AppConfig, id: &str) -> bool {
    config
        .modules
        .get(id)
        .and_then(|value| value.get("enabled"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// 写入模块启用状态，保留该模块的其他配置字段。
pub fn set_module_enabled(config: &mut AppConfig, id: &str, enabled: bool) {
    let entry = config
        .modules
        .entry(id.to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if !entry.is_object() {
        *entry = Value::Object(Map::new());
    }
    if let Some(object) = entry.as_object_mut() {
        object.insert("enabled".to_string(), json!(enabled));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_enabled_reads_config_flag() {
        let mut config = AppConfig::default();
        assert!(module_enabled(&config, "countdown"), "默认倒计时为启用");
        assert!(!module_enabled(&config, "news"), "默认新闻为停用");
        assert!(!module_enabled(&config, "missing"), "缺失模块视为停用");

        set_module_enabled(&mut config, "news", true);
        assert!(module_enabled(&config, "news"));
        // 其他字段保持不变
        assert!(config.modules["news"].get("enabled").is_some());
    }

    #[test]
    fn set_module_enabled_keeps_other_fields() {
        let mut config = AppConfig::default();
        set_module_enabled(&mut config, "countdown", false);
        assert!(!module_enabled(&config, "countdown"));
        assert_eq!(config.modules["countdown"]["font_size"], json!(36));

        // 配置缺失时创建对象并写入
        config.modules.remove("news");
        set_module_enabled(&mut config, "news", true);
        assert_eq!(config.modules["news"]["enabled"], json!(true));
    }
}
