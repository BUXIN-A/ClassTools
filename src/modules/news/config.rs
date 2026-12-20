//! 网络小新闻模块配置。
//!
//! 字段与 `core::config` 中 `modules.news` 的默认 JSON 一一对应（蛇形键）：
//! `enabled` 由管理器维护，其余字段控制显示方式与小窗行为。
//!
//! - 枚举类字段统一使用字符串，非法值在 [`NewsConfig::normalized`] 中回退默认；
//! - 数值字段在 [`NewsConfig::normalized`] 中裁剪到合法范围。

use serde::{Deserialize, Serialize};

/// 显示方式（键, 下拉显示名）。
pub const DISPLAY_MODES: [(&str, &str); 2] = [("window", "独立窗口"), ("mini", "左上角小窗")];
/// 小窗九宫格锚点（键, 下拉显示名），键与 `core::window::anchor_pos` 一致。
pub const ANCHORS: [(&str, &str); 9] = [
    ("top-left", "左上"),
    ("top-center", "上中"),
    ("top-right", "右上"),
    ("center-left", "左中"),
    ("center", "正中"),
    ("center-right", "右中"),
    ("bottom-left", "左下"),
    ("bottom-center", "下中"),
    ("bottom-right", "右下"),
];
/// 小窗切换间隔范围（秒，含端点）。
pub const ROTATE_SEC_RANGE: (i32, i32) = (5, 600);
/// 小窗偏移范围（逻辑像素，含端点）。
pub const MINI_OFFSET_RANGE: (i32, i32) = (-10_000, 10_000);

/// 网络小新闻模块配置（默认不启用、独立窗口显示）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NewsConfig {
    /// 模块是否启用（管理器维护，模块原样写回）。
    pub enabled: bool,
    /// 显示方式，见 [`DISPLAY_MODES`]：`window` 独立窗口，`mini` 左上角小窗。
    pub display_mode: String,
    /// 小窗九宫格锚点，见 [`ANCHORS`]。
    pub mini_anchor: String,
    /// 小窗相对锚点的水平偏移（逻辑像素）。
    pub mini_offset_x: i32,
    /// 小窗相对锚点的垂直偏移（逻辑像素）。
    pub mini_offset_y: i32,
    /// 小窗随机回顾的切换间隔（秒，5–600）。
    pub rotate_sec: i32,
}

impl Default for NewsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            display_mode: "window".to_string(),
            mini_anchor: "top-left".to_string(),
            mini_offset_x: 16,
            mini_offset_y: 16,
            rotate_sec: 15,
        }
    }
}

impl NewsConfig {
    /// 是否为小窗显示方式（非法值由 [`NewsConfig::normalized`] 回退后判断）。
    pub fn is_mini(&self) -> bool {
        self.display_mode == "mini"
    }

    /// 规范化枚举字符串与数值范围：非法值回退默认，超范围数值裁剪。
    pub fn normalized(&self) -> Self {
        let mut config = self.clone();
        config.display_mode = pick(&DISPLAY_MODES, &config.display_mode, "window");
        config.mini_anchor = pick(&ANCHORS, &config.mini_anchor, "top-left");
        config.mini_offset_x = config
            .mini_offset_x
            .clamp(MINI_OFFSET_RANGE.0, MINI_OFFSET_RANGE.1);
        config.mini_offset_y = config
            .mini_offset_y
            .clamp(MINI_OFFSET_RANGE.0, MINI_OFFSET_RANGE.1);
        config.rotate_sec = config
            .rotate_sec
            .clamp(ROTATE_SEC_RANGE.0, ROTATE_SEC_RANGE.1);
        config
    }
}

/// 取枚举字符串：合法时原样返回，否则返回 `fallback`。
fn pick(options: &[(&str, &str)], value: &str, fallback: &str) -> String {
    if options.iter().any(|(key, _)| *key == value) {
        value.to_string()
    } else {
        fallback.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_matches_default_module_json() {
        // 模块默认配置必须与 core::config 的默认模块 JSON 完全一致
        let value = crate::core::config::default_module("news").expect("默认新闻配置");
        let config: NewsConfig = serde_json::from_value(value.clone()).expect("解析默认配置");
        assert_eq!(config, NewsConfig::default());
        assert!(!config.enabled, "默认不启用");
        assert_eq!(config.display_mode, "window");
        assert_eq!(config.mini_anchor, "top-left");
        assert_eq!(config.mini_offset_x, 16);
        assert_eq!(config.mini_offset_y, 16);
        assert_eq!(config.rotate_sec, 15);
        assert_eq!(
            serde_json::to_value(&config).expect("序列化"),
            value,
            "字段与默认 JSON 必须一一对应"
        );
    }

    #[test]
    fn missing_fields_fall_back_to_defaults() {
        let config: NewsConfig = serde_json::from_value(serde_json::json!({})).expect("空对象");
        assert_eq!(config, NewsConfig::default());

        // 旧版配置只有 enabled：新字段取默认值
        let config: NewsConfig =
            serde_json::from_value(serde_json::json!({ "enabled": true })).expect("旧配置");
        assert!(config.enabled);
        assert_eq!(config.display_mode, "window");
        assert_eq!(config.rotate_sec, 15);
    }

    #[test]
    fn normalized_rejects_invalid_values() {
        let config = NewsConfig {
            display_mode: "fullscreen".to_string(),
            mini_anchor: "diagonal".to_string(),
            mini_offset_x: -99_999,
            mini_offset_y: 99_999,
            rotate_sec: 0,
            ..NewsConfig::default()
        }
        .normalized();
        assert_eq!(config.display_mode, "window");
        assert!(!config.is_mini());
        assert_eq!(config.mini_anchor, "top-left");
        assert_eq!(config.mini_offset_x, MINI_OFFSET_RANGE.0);
        assert_eq!(config.mini_offset_y, MINI_OFFSET_RANGE.1);
        assert_eq!(config.rotate_sec, ROTATE_SEC_RANGE.0);

        let config = NewsConfig {
            rotate_sec: 100_000,
            ..NewsConfig::default()
        }
        .normalized();
        assert_eq!(config.rotate_sec, ROTATE_SEC_RANGE.1);
    }

    #[test]
    fn normalized_keeps_valid_values() {
        let config = NewsConfig {
            enabled: true,
            display_mode: "mini".to_string(),
            mini_anchor: "bottom-right".to_string(),
            mini_offset_x: -24,
            mini_offset_y: 8,
            rotate_sec: 30,
        };
        assert_eq!(config.normalized(), config);
        assert!(config.is_mini());
        assert!(ANCHORS.iter().any(|(key, _)| *key == config.mini_anchor));
    }
}
