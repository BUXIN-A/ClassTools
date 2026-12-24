//! 一文模块配置。
//!
//! 字段与 `core::config` 中 `modules.article` 的默认 JSON 一一对应（蛇形键），
//! 读取时通过 `ModuleCtx::module_config`，修改后由模块写回配置。
//!
//! 枚举类字段统一使用字符串，非法值在 [`ArticleConfig::normalized`] 中回退默认；
//! 选择器配置保存在 `selectors` 映射中，键为选择器 id，值由各选择器自行解释。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::selector;

/// 尺寸模式（键, 下拉显示名）。
pub const SIZE_MODES: [(&str, &str); 3] = [
    ("auto-height", "固定宽 自适应高"),
    ("auto-fit", "完全自适应"),
    ("custom", "自定义"),
];

/// 窗口锚点（键, 下拉显示名）。
pub const ANCHORS: [(&str, &str); 9] = [
    ("top-left", "左上"),
    ("top-center", "上中"),
    ("top-right", "右上"),
    ("center-left", "左中"),
    ("center", "居中"),
    ("center-right", "右中"),
    ("bottom-left", "左下"),
    ("bottom-center", "下中"),
    ("bottom-right", "右下"),
];

/// 一文模块配置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ArticleConfig {
    /// 模块是否启用（管理器维护，模块原样写回）。
    pub enabled: bool,
    /// 正文字体，空表示系统默认字体。
    pub font: String,
    /// 正文字号（逻辑像素）。
    pub font_size: i32,
    /// 背景色 `#RRGGBB`。
    pub background: String,
    /// 文字色 `#RRGGBB`。
    pub text_color: String,
    /// 九宫格锚点，见 [`ANCHORS`]。
    pub anchor: String,
    /// 相对锚点的水平偏移（逻辑像素）。
    pub offset_x: i32,
    /// 相对锚点的垂直偏移（逻辑像素）。
    pub offset_y: i32,
    /// 尺寸模式，见 [`SIZE_MODES`]。
    pub size_mode: String,
    /// 窗口宽度（逻辑像素）。
    pub width: i32,
    /// 窗口高度（逻辑像素，仅自定义模式使用）。
    pub height: i32,
    /// 窗口圆角半径（逻辑像素，0 为直角，范围 0-60）。
    pub radius: i32,
    /// 是否始终置顶。
    pub topmost: bool,
    /// 当前选择器 id（`normal` / `week`）。
    pub selector: String,
    /// 各选择器的配置，键为选择器 id。
    pub selectors: BTreeMap<String, Value>,
}

impl Default for ArticleConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            font: String::new(),
            font_size: 15,
            background: "#14141E".to_string(),
            text_color: "#EBEBF5".to_string(),
            anchor: "center-right".to_string(),
            offset_x: -24,
            offset_y: 0,
            size_mode: "auto-height".to_string(),
            width: 380,
            height: 480,
            radius: 12,
            topmost: false,
            selector: "normal".to_string(),
            selectors: BTreeMap::new(),
        }
    }
}

impl ArticleConfig {
    /// 规范化枚举字符串与数值范围：非法值回退默认，超范围数值裁剪。
    pub fn normalized(&self) -> Self {
        let mut config = self.clone();
        config.anchor = pick(&ANCHORS, &config.anchor, "center-right");
        config.size_mode = pick(&SIZE_MODES, &config.size_mode, "auto-height");
        if !selector::known(&config.selector) {
            config.selector = "normal".to_string();
        }

        config.font_size = config.font_size.clamp(8, 96);
        config.width = config.width.clamp(180, 4000);
        config.height = config.height.clamp(120, 4000);
        config.radius = config.radius.clamp(0, 60);
        config.offset_x = config.offset_x.clamp(-100_000, 100_000);
        config.offset_y = config.offset_y.clamp(-100_000, 100_000);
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
    use serde_json::json;

    #[test]
    fn config_matches_default_module_json() {
        // 模块默认配置必须与 core::config 的默认模块 JSON 完全一致
        let value = crate::core::config::default_module("article").expect("默认一文配置");
        let config: ArticleConfig = serde_json::from_value(value.clone()).expect("解析默认配置");
        assert_eq!(config, ArticleConfig::default());
        assert_eq!(
            serde_json::to_value(&config).expect("序列化"),
            value,
            "字段与默认 JSON 必须一一对应"
        );
    }

    #[test]
    fn missing_fields_fall_back_to_defaults() {
        let config: ArticleConfig =
            serde_json::from_value(json!({ "font_size": 18 })).expect("部分字段");
        assert_eq!(config.font_size, 18);
        assert_eq!(config.anchor, "center-right");
        assert_eq!(config.size_mode, "auto-height");
        assert_eq!(config.radius, 12);
        assert_eq!(config.selector, "normal");
        assert!(config.selectors.is_empty());
    }

    #[test]
    fn normalized_replaces_invalid_values() {
        let config = ArticleConfig {
            anchor: "diagonal".to_string(),
            size_mode: "huge".to_string(),
            selector: "third-party".to_string(),
            font_size: 400,
            width: 10,
            height: 9000,
            radius: 999,
            ..ArticleConfig::default()
        };
        let normalized = config.normalized();
        assert_eq!(normalized.anchor, "center-right");
        assert_eq!(normalized.size_mode, "auto-height");
        assert_eq!(normalized.selector, "normal");
        assert_eq!(normalized.font_size, 96);
        assert_eq!(normalized.width, 180);
        assert_eq!(normalized.height, 4000);
        assert_eq!(normalized.radius, 60);
    }

    #[test]
    fn radius_defaults_and_clamps() {
        assert_eq!(ArticleConfig::default().radius, 12);
        let negative = ArticleConfig {
            radius: -5,
            ..ArticleConfig::default()
        };
        assert_eq!(negative.normalized().radius, 0, "负值夹到 0（直角）");
        let huge = ArticleConfig {
            radius: 61,
            ..ArticleConfig::default()
        };
        assert_eq!(huge.normalized().radius, 60);
        let zero = ArticleConfig {
            radius: 0,
            ..ArticleConfig::default()
        };
        assert_eq!(zero.normalized(), zero, "0 为合法值（直角）");
    }

    #[test]
    fn radius_roundtrips_through_json() {
        let config = ArticleConfig {
            radius: 24,
            ..ArticleConfig::default()
        };
        let value = serde_json::to_value(&config).expect("序列化");
        assert_eq!(value["radius"], json!(24));
        let parsed: ArticleConfig = serde_json::from_value(value).expect("反序列化");
        assert_eq!(parsed, config);
    }

    #[test]
    fn normalized_keeps_valid_values() {
        let config = ArticleConfig {
            anchor: "bottom-left".to_string(),
            size_mode: "custom".to_string(),
            selector: "week".to_string(),
            ..ArticleConfig::default()
        };
        assert_eq!(config.normalized(), config);
    }
}
