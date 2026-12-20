//! 倒计时模块配置。
//!
//! 字段与 `core::config` 中 `modules.countdown` 的默认 JSON 一一对应（蛇形键），
//! 读取时通过 `ModuleCtx::module_config`，修改后由模块写回配置。
//!
//! 枚举类字段统一使用字符串，非法值在 [`CountdownConfig::normalized`] 中回退默认，
//! 避免配置文件被手工编辑后出现无法识别的状态。

use serde::{Deserialize, Serialize};

/// 循环单位（键, 下拉显示名）。
pub const CYCLES: [(&str, &str); 7] = [
    ("none", "关闭"),
    ("year", "每年"),
    ("month", "每月"),
    ("day", "每日"),
    ("hour", "每小时"),
    ("minute", "每分钟"),
    ("second", "每秒"),
];

/// 显示格式（键, 下拉显示名）。
pub const FORMATS: [(&str, &str); 3] = [
    ("hms", "时:分:秒"),
    ("full", "N年M月D日 时:分:秒"),
    ("days", "N天 时:分:秒"),
];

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

/// 一言来源（键, 下拉显示名）。
pub const SOURCES: [(&str, &str); 3] = [
    ("local", "仅本地"),
    ("network", "仅网络"),
    ("both", "本地和网络"),
];

/// 一言配置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HitokotoConfig {
    /// 来源：`local` / `network` / `both`。
    pub source: String,
    /// 网络类型（`v1.hitokoto.cn` 的 `c` 参数），空表示全部。
    pub category: String,
    /// 刷新间隔（秒），小于等于 0 时按 60 处理。
    pub refresh_sec: i32,
    /// 一言字体，空表示系统默认字体。
    pub font: String,
    /// 是否加粗。
    pub bold: bool,
}

impl Default for HitokotoConfig {
    fn default() -> Self {
        Self {
            source: "both".to_string(),
            category: String::new(),
            refresh_sec: 60,
            font: String::new(),
            bold: false,
        }
    }
}

/// 倒计时模块配置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CountdownConfig {
    /// 模块是否启用（管理器维护，模块原样写回）。
    pub enabled: bool,
    /// 自定义标题，空表示不显示。
    pub title: String,
    /// 目标时间 `YYYY-MM-DD HH:MM:SS`。
    pub target: String,
    /// 循环单位，见 [`CYCLES`]。
    pub cycle: String,
    /// 是否把起始日计入天数。
    pub include_start_day: bool,
    /// 是否始终置顶。
    pub topmost: bool,
    /// 九宫格锚点，见 [`ANCHORS`]。
    pub anchor: String,
    /// 相对锚点的水平偏移（逻辑像素）。
    pub offset_x: i32,
    /// 相对锚点的垂直偏移（逻辑像素）。
    pub offset_y: i32,
    /// 显示格式，见 [`FORMATS`]。
    pub format: String,
    /// 倒计时字体，空表示系统默认字体。
    pub font: String,
    /// 倒计时字号（逻辑像素）。
    pub font_size: i32,
    /// 背景色 `#RRGGBB`。
    pub background: String,
    /// 文字色 `#RRGGBB`。
    pub text_color: String,
    /// 尺寸模式，见 [`SIZE_MODES`]。
    pub size_mode: String,
    /// 窗口宽度（逻辑像素）。
    pub width: i32,
    /// 窗口高度（逻辑像素）。
    pub height: i32,
    /// 圆角半径，`-1` 表示胶囊形。
    pub radius: i32,
    /// 一言配置。
    pub hitokoto: HitokotoConfig,
}

impl Default for CountdownConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            title: String::new(),
            target: "2000-06-07 00:00:00".to_string(),
            cycle: "year".to_string(),
            include_start_day: false,
            topmost: false,
            anchor: "top-center".to_string(),
            offset_x: 0,
            offset_y: 0,
            format: "hms".to_string(),
            font: String::new(),
            font_size: 36,
            background: "#14141E".to_string(),
            text_color: "#EBEBF5".to_string(),
            size_mode: "auto-fit".to_string(),
            width: 560,
            height: 110,
            radius: -1,
            hitokoto: HitokotoConfig::default(),
        }
    }
}

impl CountdownConfig {
    /// 规范化枚举字符串与数值范围：非法值回退默认，超范围数值裁剪。
    pub fn normalized(&self) -> Self {
        let mut config = self.clone();
        config.cycle = pick(&CYCLES, &config.cycle, "year");
        config.format = pick(&FORMATS, &config.format, "hms");
        config.size_mode = pick(&SIZE_MODES, &config.size_mode, "auto-fit");
        config.anchor = pick(&ANCHORS, &config.anchor, "top-center");
        config.hitokoto.source = pick(&SOURCES, &config.hitokoto.source, "both");

        config.font_size = config.font_size.clamp(8, 200);
        config.width = config.width.clamp(200, 8000);
        config.height = config.height.clamp(60, 8000);
        config.radius = config.radius.clamp(-1, 60);
        config.offset_x = config.offset_x.clamp(-100_000, 100_000);
        config.offset_y = config.offset_y.clamp(-100_000, 100_000);
        config.hitokoto.refresh_sec = config.hitokoto.refresh_sec.clamp(0, 86_400);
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
        let value = crate::core::config::default_module("countdown").expect("默认倒计时配置");
        let config: CountdownConfig = serde_json::from_value(value.clone()).expect("解析默认配置");
        assert_eq!(config, CountdownConfig::default());
        assert_eq!(
            serde_json::to_value(&config).expect("序列化"),
            value,
            "字段与默认 JSON 必须一一对应"
        );
    }

    #[test]
    fn missing_fields_fall_back_to_defaults() {
        let config: CountdownConfig =
            serde_json::from_value(json!({ "title": "高考" })).expect("部分字段");
        assert_eq!(config.title, "高考");
        assert_eq!(config.font_size, 36);
        assert_eq!(config.hitokoto.refresh_sec, 60);
        assert_eq!(config.hitokoto.source, "both");
    }

    #[test]
    fn normalized_replaces_invalid_enums() {
        let config = CountdownConfig {
            cycle: "weekly".to_string(),
            format: "unknown".to_string(),
            size_mode: "huge".to_string(),
            anchor: "diagonal".to_string(),
            font_size: 400,
            radius: 999,
            hitokoto: HitokotoConfig {
                source: "somewhere".to_string(),
                refresh_sec: -5,
                ..HitokotoConfig::default()
            },
            ..CountdownConfig::default()
        };
        let normalized = config.normalized();
        assert_eq!(normalized.cycle, "year");
        assert_eq!(normalized.format, "hms");
        assert_eq!(normalized.size_mode, "auto-fit");
        assert_eq!(normalized.anchor, "top-center");
        assert_eq!(normalized.font_size, 200);
        assert_eq!(normalized.radius, 60);
        assert_eq!(normalized.hitokoto.source, "both");
        assert_eq!(normalized.hitokoto.refresh_sec, 0);
    }

    #[test]
    fn normalized_keeps_valid_values() {
        let config = CountdownConfig {
            cycle: "month".to_string(),
            format: "days".to_string(),
            size_mode: "custom".to_string(),
            anchor: "bottom-right".to_string(),
            radius: -1,
            ..CountdownConfig::default()
        };
        assert_eq!(config.normalized(), config);
    }
}
