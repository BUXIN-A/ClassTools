//! 网络小新闻模块配置。
//!
//! 字段与 `core::config` 中 `modules.news` 的默认 JSON 一一对应（蛇形键）：
//! 启用后以桌面小窗常驻显示，这些字段控制小窗的位置、尺寸、外观与刷新/滚动节奏。
//!
//! - 枚举类字段统一使用字符串，非法值在 [`NewsConfig::normalized`] 中回退默认；
//! - 颜色与数值字段在 [`NewsConfig::normalized`] 中校验/裁剪到合法范围；
//! - 兼容旧版小窗配置：`mini_anchor` / `mini_offset_x` / `mini_offset_y` 通过 serde alias
//!   迁移到 `anchor` / `offset_x` / `offset_y`，旧版的 `display_mode` 等未知字段读取时忽略。

use serde::{Deserialize, Serialize};

/// 小窗九宫格锚点（键, 下拉显示名），键与 `core::window::anchor_pos` 一致。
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
/// 小窗偏移范围（逻辑像素，含端点）。
pub const OFFSET_RANGE: (i32, i32) = (-10_000, 10_000);
/// 小窗宽度范围（逻辑像素，含端点）。
pub const WIDTH_RANGE: (i32, i32) = (160, 1200);
/// 小窗高度范围（逻辑像素，含端点）。
pub const HEIGHT_RANGE: (i32, i32) = (100, 1200);
/// 正文字号范围（逻辑像素，含端点）。
pub const FONT_SIZE_RANGE: (i32, i32) = (8, 32);
/// 随机回顾切换间隔范围（秒，含端点）。
pub const ROTATE_SEC_RANGE: (i32, i32) = (5, 600);
/// 内容自动滚动间隔范围（秒，含端点）。
pub const SCROLL_SEC_RANGE: (i32, i32) = (1, 120);
/// 默认背景色。
pub const DEFAULT_BACKGROUND: &str = "#14141E";
/// 默认文字色。
pub const DEFAULT_TEXT_COLOR: &str = "#EBEBF5";

/// 网络小新闻模块配置（默认不启用；启用后以桌面小窗常驻显示）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NewsConfig {
    /// 模块是否启用（管理器维护，模块原样写回）。
    pub enabled: bool,
    /// 九宫格锚点，见 [`ANCHORS`]。
    #[serde(alias = "mini_anchor")]
    pub anchor: String,
    /// 相对锚点的水平偏移（逻辑像素）。
    #[serde(alias = "mini_offset_x")]
    pub offset_x: i32,
    /// 相对锚点的垂直偏移（逻辑像素）。
    #[serde(alias = "mini_offset_y")]
    pub offset_y: i32,
    /// 小窗宽度（逻辑像素，160–1200）。
    pub width: i32,
    /// 小窗高度（逻辑像素，100–1200）。
    pub height: i32,
    /// 正文字号（逻辑像素，8–32）。
    pub font_size: i32,
    /// 背景色 `#RRGGBB`。
    pub background: String,
    /// 文字色 `#RRGGBB`。
    pub text_color: String,
    /// 是否始终置顶。
    pub topmost: bool,
    /// 随机回顾的切换间隔（秒，5–600）。
    pub rotate_sec: i32,
    /// 内容超出可视高度时的自动滚动间隔（秒，1–120）。
    pub scroll_sec: i32,
}

impl Default for NewsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            anchor: "top-left".to_string(),
            offset_x: 16,
            offset_y: 16,
            width: 320,
            height: 300,
            font_size: 12,
            background: DEFAULT_BACKGROUND.to_string(),
            text_color: DEFAULT_TEXT_COLOR.to_string(),
            topmost: true,
            rotate_sec: 15,
            scroll_sec: 5,
        }
    }
}

impl NewsConfig {
    /// 规范化枚举字符串、颜色与数值范围：非法值回退默认，超范围数值裁剪。
    pub fn normalized(&self) -> Self {
        let mut config = self.clone();
        config.anchor = pick(&ANCHORS, &config.anchor, "top-left");
        config.offset_x = config.offset_x.clamp(OFFSET_RANGE.0, OFFSET_RANGE.1);
        config.offset_y = config.offset_y.clamp(OFFSET_RANGE.0, OFFSET_RANGE.1);
        config.width = config.width.clamp(WIDTH_RANGE.0, WIDTH_RANGE.1);
        config.height = config.height.clamp(HEIGHT_RANGE.0, HEIGHT_RANGE.1);
        config.font_size = config.font_size.clamp(FONT_SIZE_RANGE.0, FONT_SIZE_RANGE.1);
        config.background = normalize_color(&config.background, DEFAULT_BACKGROUND);
        config.text_color = normalize_color(&config.text_color, DEFAULT_TEXT_COLOR);
        config.rotate_sec = config
            .rotate_sec
            .clamp(ROTATE_SEC_RANGE.0, ROTATE_SEC_RANGE.1);
        config.scroll_sec = config
            .scroll_sec
            .clamp(SCROLL_SEC_RANGE.0, SCROLL_SEC_RANGE.1);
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

/// 规范化 `#RRGGBB` 颜色文本：合法时返回去掉首尾空白后的文本，否则返回 `fallback`。
fn normalize_color(value: &str, fallback: &str) -> String {
    let text = value.trim();
    let valid = text.len() == 7
        && text.starts_with('#')
        && text[1..].bytes().all(|byte| byte.is_ascii_hexdigit());
    if valid {
        text.to_string()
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
        let value = crate::core::config::default_module("news").expect("默认新闻配置");
        let config: NewsConfig = serde_json::from_value(value.clone()).expect("解析默认配置");
        assert_eq!(config, NewsConfig::default());
        assert!(!config.enabled, "默认不启用");
        assert_eq!(config.anchor, "top-left");
        assert_eq!(config.offset_x, 16);
        assert_eq!(config.offset_y, 16);
        assert_eq!(config.width, 320);
        assert_eq!(config.height, 300);
        assert_eq!(config.font_size, 12);
        assert_eq!(config.background, "#14141E");
        assert_eq!(config.text_color, "#EBEBF5");
        assert!(config.topmost);
        assert_eq!(config.rotate_sec, 15);
        assert_eq!(config.scroll_sec, 5);
        assert_eq!(
            serde_json::to_value(&config).expect("序列化"),
            value,
            "字段与默认 JSON 必须一一对应"
        );
    }

    #[test]
    fn missing_fields_fall_back_to_defaults() {
        let config: NewsConfig = serde_json::from_value(json!({})).expect("空对象");
        assert_eq!(config, NewsConfig::default());

        // 旧版配置只有 enabled：新字段取默认值
        let config: NewsConfig =
            serde_json::from_value(json!({ "enabled": true })).expect("旧配置");
        assert!(config.enabled);
        assert_eq!(config.anchor, "top-left");
        assert_eq!(config.width, 320);
        assert_eq!(config.font_size, 12);
        assert_eq!(config.scroll_sec, 5);
        assert_eq!(config.rotate_sec, 15);
    }

    #[test]
    fn legacy_mini_keys_are_migrated() {
        // 旧版“小窗模式”配置：mini_* 迁移到新字段，display_mode 等未知字段被忽略
        let config: NewsConfig = serde_json::from_value(json!({
            "enabled": true,
            "display_mode": "mini",
            "mini_anchor": "bottom-right",
            "mini_offset_x": -24,
            "mini_offset_y": 8,
            "rotate_sec": 30
        }))
        .expect("旧版小窗配置");
        assert!(config.enabled);
        assert_eq!(config.anchor, "bottom-right");
        assert_eq!(config.offset_x, -24);
        assert_eq!(config.offset_y, 8);
        assert_eq!(config.rotate_sec, 30);
        // 旧版没有的字段取默认值
        assert_eq!(config.width, 320);
        assert_eq!(config.height, 300);
        assert_eq!(config.font_size, 12);
        assert_eq!(config.scroll_sec, 5);
        assert!(config.topmost);

        // 序列化结果只有新字段
        let value = serde_json::to_value(&config).expect("序列化");
        assert!(value.get("display_mode").is_none());
        assert!(value.get("mini_anchor").is_none());
        assert_eq!(value["anchor"], json!("bottom-right"));
    }

    #[test]
    fn normalized_rejects_invalid_values() {
        let config = NewsConfig {
            anchor: "diagonal".to_string(),
            offset_x: -99_999,
            offset_y: 99_999,
            width: 10,
            height: 10,
            font_size: 0,
            background: "red".to_string(),
            text_color: "#12345".to_string(),
            rotate_sec: 0,
            scroll_sec: 0,
            ..NewsConfig::default()
        }
        .normalized();
        assert_eq!(config.anchor, "top-left");
        assert_eq!(config.offset_x, OFFSET_RANGE.0);
        assert_eq!(config.offset_y, OFFSET_RANGE.1);
        assert_eq!(config.width, WIDTH_RANGE.0);
        assert_eq!(config.height, HEIGHT_RANGE.0);
        assert_eq!(config.font_size, FONT_SIZE_RANGE.0);
        assert_eq!(config.background, DEFAULT_BACKGROUND);
        assert_eq!(config.text_color, DEFAULT_TEXT_COLOR);
        assert_eq!(config.rotate_sec, ROTATE_SEC_RANGE.0);
        assert_eq!(config.scroll_sec, SCROLL_SEC_RANGE.0);

        // 超出上限同样裁剪
        let config = NewsConfig {
            width: 99_999,
            height: 99_999,
            font_size: 999,
            rotate_sec: 100_000,
            scroll_sec: 100_000,
            ..NewsConfig::default()
        }
        .normalized();
        assert_eq!(config.width, WIDTH_RANGE.1);
        assert_eq!(config.height, HEIGHT_RANGE.1);
        assert_eq!(config.font_size, FONT_SIZE_RANGE.1);
        assert_eq!(config.rotate_sec, ROTATE_SEC_RANGE.1);
        assert_eq!(config.scroll_sec, SCROLL_SEC_RANGE.1);
    }

    #[test]
    fn normalized_keeps_valid_values() {
        let config = NewsConfig {
            enabled: true,
            anchor: "bottom-right".to_string(),
            offset_x: -24,
            offset_y: 8,
            width: 480,
            height: 360,
            font_size: 16,
            background: "#0F172A".to_string(),
            text_color: "#e2e8f0".to_string(),
            topmost: false,
            rotate_sec: 30,
            scroll_sec: 8,
        };
        assert_eq!(config.normalized(), config);
        assert!(ANCHORS.iter().any(|(key, _)| *key == config.anchor));
    }
}
