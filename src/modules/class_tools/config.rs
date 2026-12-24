//! 班级工具模块配置。
//!
//! 字段与 `core::config` 中 `modules.class_tools` 的默认 JSON 一一对应（蛇形键）：
//! `ball`（悬浮球）、`picker`（班级抽取）、`blackboard`（黑板）。
//!
//! 约定：
//! - 枚举类字段统一使用字符串，非法值在 [`ClassToolsConfig::normalized`] 中回退默认；
//! - 数值字段在 [`ClassToolsConfig::normalized`] 中裁剪到合法范围；
//! - 班级抽取与黑板的字段本阶段只保证结构、默认值与范围稳定，
//!   具体解释由对应工具（Task 7 / Task 8）读取，字段名不再变更。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// 悬浮球不透明度范围（含端点）。
pub const BALL_OPACITY_RANGE: (f32, f32) = (0.5, 1.0);
/// 悬浮球直径范围（逻辑像素，含端点）。
pub const BALL_SIZE_RANGE: (f32, f32) = (40.0, 128.0);
/// 单次抽取人数范围（含端点）。
pub const PICKER_COUNT_RANGE: (i32, i32) = (1, 100);
/// 抽取方式（键, 下拉显示名）。
pub const PICKER_MODES: [(&str, &str); 2] = [("manual", "手动停止"), ("auto", "等待 3 秒自动停止")];
/// 掌拒识别方式（键, 下拉显示名）。
pub const PALM_MODES: [(&str, &str); 2] = [("off", "关闭"), ("area", "按接触面积")];
/// 笔迹粗细范围（含端点）。
pub const PEN_WIDTH_RANGE: (f32, f32) = (1.0, 32.0);
/// 橡皮粗细范围（含端点）。
pub const ERASER_WIDTH_RANGE: (f32, f32) = (8.0, 80.0);
/// 掌拒面积阈值范围（逻辑像素平方）。
pub const PALM_AREA_RANGE: (f32, f32) = (1.0, 100_000.0);

/// 班级工具模块配置。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClassToolsConfig {
    /// 模块是否启用（管理器维护，模块原样写回）。
    pub enabled: bool,
    /// 悬浮球配置。
    pub ball: BallConfig,
    /// 班级抽取配置。
    pub picker: PickerConfig,
    /// 黑板配置。
    pub blackboard: BlackboardConfig,
}

impl ClassToolsConfig {
    /// 规范化枚举字符串与数值范围：非法值回退默认，超范围数值裁剪。
    pub fn normalized(&self) -> Self {
        let mut config = self.clone();
        config.ball.opacity = config
            .ball
            .opacity
            .clamp(BALL_OPACITY_RANGE.0, BALL_OPACITY_RANGE.1);
        config.ball.size = config.ball.size.clamp(BALL_SIZE_RANGE.0, BALL_SIZE_RANGE.1);
        config.ball.x = config
            .ball
            .x
            .map(|value| value.clamp(-100_000.0, 100_000.0));
        config.ball.y = config
            .ball
            .y
            .map(|value| value.clamp(-100_000.0, 100_000.0));

        config.picker.mode = pick(&PICKER_MODES, &config.picker.mode, "manual");
        config.picker.count = config
            .picker
            .count
            .clamp(PICKER_COUNT_RANGE.0, PICKER_COUNT_RANGE.1);

        config.blackboard.pen_width = config
            .blackboard
            .pen_width
            .clamp(PEN_WIDTH_RANGE.0, PEN_WIDTH_RANGE.1);
        config.blackboard.eraser_width = config
            .blackboard
            .eraser_width
            .clamp(ERASER_WIDTH_RANGE.0, ERASER_WIDTH_RANGE.1);
        config.blackboard.palm_mode = pick(&PALM_MODES, &config.blackboard.palm_mode, "area");
        config.blackboard.palm_area = config
            .blackboard
            .palm_area
            .clamp(PALM_AREA_RANGE.0, PALM_AREA_RANGE.1);
        config
    }
}

/// 悬浮球配置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BallConfig {
    /// 球体不透明度（0.5–1.0）。
    #[serde(serialize_with = "serialize_opacity")]
    pub opacity: f32,
    /// 球体直径（逻辑像素，40–128）；展开窗口、环形半径与工具图标按其等比缩放。
    pub size: f32,
    /// 是否播放环形展开/收起动画。
    pub animation: bool,
    /// 收起状态下球窗口左上角水平坐标（逻辑像素），`None` 表示使用默认位置。
    pub x: Option<f32>,
    /// 收起状态下球窗口左上角垂直坐标（逻辑像素），`None` 表示使用默认位置。
    pub y: Option<f32>,
    /// 是否在展开环中显示“班级抽取”。
    pub picker: bool,
    /// 是否在展开环中显示“黑板”。
    pub blackboard: bool,
}

impl Default for BallConfig {
    fn default() -> Self {
        Self {
            opacity: 0.9,
            size: 64.0,
            animation: true,
            x: None,
            y: None,
            picker: true,
            blackboard: true,
        }
    }
}

/// 班级抽取配置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PickerConfig {
    /// 当前数据源文件名（`data\class\` 下的 `.csv` / `.json`），空表示未选择。
    pub source: String,
    /// 是否允许重复抽取；关闭时排除已抽取过的姓名。
    pub allow_repeat: bool,
    /// 抽取方式，见 [`PICKER_MODES`]。
    pub mode: String,
    /// 单次抽取人数（1–100）。
    pub count: i32,
    /// 关闭窗口后是否保留抽取结果（再次打开仍显示上次结果）。
    pub keep_result: bool,
    /// 始终置顶：抽取窗口显示在其他窗口之上。
    pub topmost: bool,
    /// 分类筛选：维度名 → 勾选值列表（空列表表示该维度不限制）。
    pub filters: BTreeMap<String, Vec<String>>,
}

impl Default for PickerConfig {
    fn default() -> Self {
        Self {
            source: String::new(),
            allow_repeat: true,
            mode: "manual".to_string(),
            count: 1,
            keep_result: true,
            topmost: true,
            filters: BTreeMap::new(),
        }
    }
}

/// 黑板配置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BlackboardConfig {
    /// 背景色 `#RRGGBB`。
    pub background: String,
    /// 笔迹颜色 `#RRGGBB`。
    pub pen_color: String,
    /// 笔迹粗细（逻辑像素，1–32）。
    pub pen_width: f32,
    /// 橡皮粗细（逻辑像素，8–80）。
    pub eraser_width: f32,
    /// 掌拒识别方式，见 [`PALM_MODES`]。
    pub palm_mode: String,
    /// 掌拒面积阈值（逻辑像素平方）。
    pub palm_area: f32,
}

impl Default for BlackboardConfig {
    fn default() -> Self {
        Self {
            background: "#20463A".to_string(),
            pen_color: "#FFFFFF".to_string(),
            pen_width: 4.0,
            eraser_width: 24.0,
            palm_mode: "area".to_string(),
            palm_area: 400.0,
        }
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

/// 序列化不透明度：保留 3 位小数。
///
/// f32 直接转 f64 会写出 `0.8999999761581421` 这样的噪声，
/// 这里按 3 位小数取整，保证 `config.json` 与默认 JSON 一致。
fn serialize_opacity<S>(value: &f32, serializer: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    let rounded = (f64::from(*value) * 1000.0).round() / 1000.0;
    serializer.serialize_f64(rounded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn config_matches_default_module_json() {
        // 模块默认配置必须与 core::config 的默认模块 JSON 完全一致
        let value = crate::core::config::default_module("class_tools").expect("默认班级工具配置");
        let config: ClassToolsConfig = serde_json::from_value(value.clone()).expect("解析默认配置");
        assert_eq!(config, ClassToolsConfig::default());
        assert_eq!(
            serde_json::to_value(&config).expect("序列化"),
            value,
            "字段与默认 JSON 必须一一对应"
        );
    }

    #[test]
    fn missing_fields_fall_back_to_defaults() {
        let config: ClassToolsConfig =
            serde_json::from_value(json!({ "enabled": true, "ball": { "opacity": 0.6 } }))
                .expect("部分字段");
        assert!(config.enabled);
        assert_eq!(config.ball.opacity, 0.6);
        assert_eq!(config.ball.size, 64.0, "默认直径为 64");
        assert!(config.ball.animation);
        assert_eq!(config.ball.x, None);
        assert_eq!(config.picker.count, 1);
        assert_eq!(config.picker.mode, "manual");
        assert!(config.picker.keep_result, "默认保留抽取结果");
        assert!(config.picker.topmost, "默认始终置顶");
        assert!(config.picker.filters.is_empty());
        assert_eq!(config.blackboard.background, "#20463A");
        assert_eq!(config.blackboard.pen_width, 4.0);
        assert_eq!(config.blackboard.palm_mode, "area");
    }

    #[test]
    fn filters_roundtrip_as_string_lists() {
        let mut config = ClassToolsConfig::default();
        config
            .picker
            .filters
            .insert("组".to_string(), vec!["1".to_string(), "3".to_string()]);
        config
            .picker
            .filters
            .insert("年级".to_string(), vec!["高一".to_string()]);

        let value = serde_json::to_value(&config).expect("序列化");
        assert_eq!(value["picker"]["filters"]["组"], json!(["1", "3"]));
        let restored: ClassToolsConfig = serde_json::from_value(value).expect("反序列化");
        assert_eq!(restored, config);
    }

    #[test]
    fn normalized_clamps_ranges() {
        let config = ClassToolsConfig {
            ball: BallConfig {
                opacity: 2.5,
                size: 500.0,
                x: Some(1.0e9),
                y: Some(-1.0e9),
                ..BallConfig::default()
            },
            picker: PickerConfig {
                mode: "random".to_string(),
                count: 0,
                ..PickerConfig::default()
            },
            blackboard: BlackboardConfig {
                pen_width: 100.0,
                eraser_width: 1.0,
                palm_mode: "everywhere".to_string(),
                palm_area: 0.0,
                ..BlackboardConfig::default()
            },
            ..ClassToolsConfig::default()
        };
        let normalized = config.normalized();
        assert_eq!(normalized.ball.opacity, 1.0);
        assert_eq!(normalized.ball.size, 128.0);
        assert_eq!(normalized.ball.x, Some(100_000.0));
        assert_eq!(normalized.ball.y, Some(-100_000.0));
        assert_eq!(normalized.picker.mode, "manual");
        assert_eq!(normalized.picker.count, 1);
        assert!(normalized.picker.topmost, "默认始终置顶");
        assert_eq!(normalized.blackboard.pen_width, 32.0);
        assert_eq!(normalized.blackboard.eraser_width, 8.0);
        assert_eq!(normalized.blackboard.palm_mode, "area");
        assert_eq!(normalized.blackboard.palm_area, 1.0);
    }

    #[test]
    fn normalized_keeps_valid_values() {
        let mut config = ClassToolsConfig::default();
        config.ball.opacity = 0.5;
        config.ball.size = 40.0;
        config.picker.mode = "auto".to_string();
        config.picker.count = 100;
        config.picker.keep_result = false;
        config.picker.topmost = false;
        config.blackboard.palm_mode = "off".to_string();
        assert_eq!(config.normalized(), config);
    }

    #[test]
    fn topmost_roundtrips_and_is_not_rewritten() {
        // 布尔值在规范化中原样保留（false 不会被改回默认 true）
        let value = json!({ "picker": { "topmost": false } });
        let config: ClassToolsConfig = serde_json::from_value(value).expect("解析配置");
        assert!(!config.picker.topmost);
        assert!(!config.normalized().picker.topmost);

        let default_value = crate::core::config::default_module("class_tools").expect("默认配置");
        assert_eq!(default_value["picker"]["topmost"], json!(true));
        assert_eq!(
            serde_json::to_value(ClassToolsConfig::default()).expect("序列化")["picker"]["topmost"],
            json!(true)
        );
    }
}
