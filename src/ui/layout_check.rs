//! 桌面组件显示位置检查。
//!
//! 管理器总览页用本模块估算各已启用桌面组件（倒计时、一文、网络小新闻、
//! 班级工具悬浮球）的窗口矩形，并两两检查是否重叠，帮助用户调整锚点与偏移。
//! 位置与尺寸完全依据配置推算，属于估算值，不读取窗口运行时状态。

use egui::{Rect, Vec2, pos2};
use serde_json::{Map, Value};

use crate::core::config::AppConfig;
use crate::core::module::module_enabled;
use crate::core::window::{anchor_pos, clamp_to_work_area, primary_work_area};

/// 无法读取主屏工作区时的兜底工作区尺寸（逻辑像素）。
const FALLBACK_WORK_SIZE: Vec2 = Vec2::new(1920.0, 1080.0);
/// 倒计时自适应高度模式（`auto-height` / `auto-fit`）的估算高度。
const COUNTDOWN_AUTO_HEIGHT: f32 = 140.0;
/// 倒计时 `auto-fit` 宽度占配置宽度的比例。
const COUNTDOWN_AUTO_FIT_RATIO: f32 = 0.6;
/// 倒计时 `auto-fit` 宽度的下限。
const COUNTDOWN_AUTO_FIT_MIN_WIDTH: f32 = 220.0;
/// 一文自适应高度的下限。
const ARTICLE_AUTO_MIN_HEIGHT: f32 = 160.0;
/// 一文 `auto-height` 高度占配置高度的比例。
const ARTICLE_AUTO_HEIGHT_RATIO: f32 = 0.45;
/// 一文 `auto-fit` 高度占配置高度的比例。
const ARTICLE_AUTO_FIT_HEIGHT_RATIO: f32 = 0.3;
/// 悬浮球默认直径（逻辑像素）。
const BALL_DEFAULT_SIZE: f32 = 64.0;
/// 悬浮球直径范围（逻辑像素）。
const BALL_SIZE_RANGE: (f32, f32) = (40.0, 128.0);
/// 悬浮球默认位置距工作区右/下边缘的距离（逻辑像素）。
const BALL_EDGE_MARGIN: f32 = 24.0;

/// 参与位置检查的桌面组件窗口。
pub struct WindowSlot {
    /// 模块 id（与配置中的 `modules` 键一致）。
    pub id: &'static str,
    /// 组件显示名（用于提示文案）。
    pub name: &'static str,
    /// 估算的窗口矩形（逻辑像素）。
    pub rect: egui::Rect,
}

/// 主显示器工作区（逻辑像素）。
///
/// 复用 [`primary_work_area`] 并以 `pixels_per_point` 把物理像素换算为逻辑像素；
/// 区域无效时回退到 1920×1080。
pub fn work_area_points(ppp: f32) -> egui::Rect {
    let ppp = ppp.max(0.05);
    let physical = primary_work_area();
    let min = pos2(physical.left() / ppp, physical.top() / ppp);
    let max = pos2(physical.right() / ppp, physical.bottom() / ppp);
    if max.x > min.x && max.y > min.y {
        Rect::from_min_max(min, max)
    } else {
        Rect::from_min_max(
            pos2(0.0, 0.0),
            pos2(FALLBACK_WORK_SIZE.x, FALLBACK_WORK_SIZE.y),
        )
    }
}

/// 估算当前已启用并会显示窗口的桌面组件（按倒计时、一文、网络小新闻、
/// 班级工具悬浮球的顺序返回）。
///
/// 配置字段缺失或类型不符时一律按该模块的默认值估算，不 panic。
pub fn enabled_slots(config: &AppConfig, work: egui::Rect) -> Vec<WindowSlot> {
    let mut slots = Vec::new();

    // 倒计时：支持自定义 / 固定宽自适应高 / 完全自适应三种尺寸模式
    if module_enabled(config, "countdown") {
        let obj = module_obj(config, "countdown");
        let width = int_of(obj, &["width"], 560).max(1) as f32;
        let height = int_of(obj, &["height"], 110).max(1) as f32;
        let size = match text_of(obj, &["size_mode"], "auto-fit") {
            "custom" => Vec2::new(width, height),
            "auto-height" => Vec2::new(width, COUNTDOWN_AUTO_HEIGHT),
            // 未知取值与倒计时配置规范化一致，回退到完全自适应
            _ => Vec2::new(
                (width * COUNTDOWN_AUTO_FIT_RATIO).max(COUNTDOWN_AUTO_FIT_MIN_WIDTH),
                COUNTDOWN_AUTO_HEIGHT,
            ),
        };
        let rect = anchored_rect(
            text_of(obj, &["anchor"], "top-center"),
            (int_of(obj, &["offset_x"], 0), int_of(obj, &["offset_y"], 0)),
            size,
            work,
        );
        slots.push(WindowSlot {
            id: "countdown",
            name: "倒计时",
            rect,
        });
    }

    // 一文：自适应高度按自然高度比例粗略估算，避免依赖实际排版
    if module_enabled(config, "article") {
        let obj = module_obj(config, "article");
        let width = int_of(obj, &["width"], 380).max(1) as f32;
        let height = int_of(obj, &["height"], 480).max(1) as f32;
        let size = match text_of(obj, &["size_mode"], "auto-height") {
            "custom" => Vec2::new(width, height),
            "auto-fit" => Vec2::new(
                width,
                (height * ARTICLE_AUTO_FIT_HEIGHT_RATIO).max(ARTICLE_AUTO_MIN_HEIGHT),
            ),
            // 未知取值与一文配置规范化一致，回退到固定宽自适应高
            _ => Vec2::new(
                width,
                (height * ARTICLE_AUTO_HEIGHT_RATIO).max(ARTICLE_AUTO_MIN_HEIGHT),
            ),
        };
        let rect = anchored_rect(
            text_of(obj, &["anchor"], "center-right"),
            (
                int_of(obj, &["offset_x"], -24),
                int_of(obj, &["offset_y"], 0),
            ),
            size,
            work,
        );
        slots.push(WindowSlot {
            id: "article",
            name: "一文",
            rect,
        });
    }

    // 网络小新闻：固定宽高；兼容旧版 mini_anchor / mini_offset_x / mini_offset_y 键名
    if module_enabled(config, "news") {
        let obj = module_obj(config, "news");
        let width = int_of(obj, &["width"], 320).max(1) as f32;
        let height = int_of(obj, &["height"], 300).max(1) as f32;
        let rect = anchored_rect(
            text_of(obj, &["anchor", "mini_anchor"], "top-left"),
            (
                int_of(obj, &["offset_x", "mini_offset_x"], 16),
                int_of(obj, &["offset_y", "mini_offset_y"], 16),
            ),
            Vec2::new(width, height),
            work,
        );
        slots.push(WindowSlot {
            id: "news",
            name: "网络小新闻",
            rect,
        });
    }

    // 班级工具悬浮球：按模块启用纳入；坐标缺失时与悬浮球默认位置一致
    if module_enabled(config, "class_tools") {
        let ball = module_obj(config, "class_tools")
            .and_then(|obj| obj.get("ball"))
            .and_then(Value::as_object);
        let size =
            num_of(ball, &["size"], BALL_DEFAULT_SIZE).clamp(BALL_SIZE_RANGE.0, BALL_SIZE_RANGE.1);
        let pos = match (opt_num_of(ball, &["x"]), opt_num_of(ball, &["y"])) {
            (Some(x), Some(y)) => pos2(x, y),
            // 任一座标缺失时取默认位置：工作区右下角，距右/下边缘各 24
            _ => pos2(
                work.right() - size - BALL_EDGE_MARGIN,
                work.bottom() - size - BALL_EDGE_MARGIN,
            ),
        };
        let ball_size = Vec2::splat(size);
        let rect = Rect::from_min_size(clamp_to_work_area(pos, ball_size, work), ball_size);
        slots.push(WindowSlot {
            id: "class_tools",
            name: "班级工具悬浮球",
            rect,
        });
    }

    slots
}

/// 两两检查组件窗口是否重叠，返回重叠的组件名称对（按 `slots` 顺序去重）。
///
/// 交集面积不超过 1 平方逻辑像素（贴边、擦边）不计为重叠。
pub fn find_overlaps(slots: &[WindowSlot]) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    for (index, first) in slots.iter().enumerate() {
        for second in &slots[index + 1..] {
            let intersection = first.rect.intersect(second.rect);
            let area = intersection.width().max(0.0) * intersection.height().max(0.0);
            if area > 1.0 {
                let pair = (first.name.to_string(), second.name.to_string());
                if !pairs.contains(&pair) {
                    pairs.push(pair);
                }
            }
        }
    }
    pairs
}

/// 读取模块配置对象；模块缺失或不是 JSON 对象时返回 `None`。
fn module_obj<'a>(config: &'a AppConfig, id: &str) -> Option<&'a Map<String, Value>> {
    config.modules.get(id).and_then(Value::as_object)
}

/// 按顺序读取第一个存在的字段（多个键名用于兼容旧版配置）。
fn field<'a>(obj: Option<&'a Map<String, Value>>, keys: &[&str]) -> Option<&'a Value> {
    let obj = obj?;
    keys.iter().find_map(|key| obj.get(*key))
}

/// 读取字符串字段，缺失或类型不符时返回默认值。
fn text_of<'a>(obj: Option<&'a Map<String, Value>>, keys: &[&str], default: &'a str) -> &'a str {
    field(obj, keys).and_then(Value::as_str).unwrap_or(default)
}

/// 读取整数字段（兼容浮点写法），缺失、类型不符或非有限数时返回默认值。
fn int_of(obj: Option<&Map<String, Value>>, keys: &[&str], default: i32) -> i32 {
    field(obj, keys)
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite())
        .map(|value| value.round() as i32)
        .unwrap_or(default)
}

/// 读取浮点字段，缺失或类型不符时返回默认值。
fn num_of(obj: Option<&Map<String, Value>>, keys: &[&str], default: f32) -> f32 {
    opt_num_of(obj, keys).unwrap_or(default)
}

/// 读取可选的浮点字段（仅接受有限数字）。
fn opt_num_of(obj: Option<&Map<String, Value>>, keys: &[&str]) -> Option<f32> {
    field(obj, keys)
        .and_then(Value::as_f64)
        .map(|value| value as f32)
        .filter(|value| value.is_finite())
}

/// 按九宫格锚点与偏移计算窗口矩形，并限制在工作区内。
fn anchored_rect(anchor: &str, offset: (i32, i32), size: Vec2, work: Rect) -> Rect {
    let pos = anchor_pos(anchor, offset, size, work);
    Rect::from_min_size(clamp_to_work_area(pos, size, work), size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::module::set_module_enabled;
    use egui::Pos2;
    use serde_json::json;

    /// 默认测试工作区：1920×1080，原点在左上角。
    fn area() -> Rect {
        Rect::from_min_max(Pos2::ZERO, pos2(1920.0, 1080.0))
    }

    /// 默认配置并启用全部四个桌面组件。
    fn all_enabled() -> AppConfig {
        let mut config = AppConfig::default();
        for id in ["countdown", "article", "news", "class_tools"] {
            set_module_enabled(&mut config, id, true);
        }
        config
    }

    /// 修改新闻小窗的锚点与偏移。
    fn set_news(config: &mut AppConfig, anchor: &str, offset_x: i32, offset_y: i32) {
        let news = config
            .modules
            .entry("news".to_string())
            .or_insert_with(|| json!({ "enabled": true }));
        if let Some(obj) = news.as_object_mut() {
            obj.insert("anchor".to_string(), json!(anchor));
            obj.insert("offset_x".to_string(), json!(offset_x));
            obj.insert("offset_y".to_string(), json!(offset_y));
        }
    }

    #[test]
    fn default_layout_has_no_overlaps() {
        let config = all_enabled();
        let slots = enabled_slots(&config, area());
        let ids: Vec<&str> = slots.iter().map(|slot| slot.id).collect();
        assert_eq!(ids, ["countdown", "article", "news", "class_tools"]);

        // 倒计时：顶部居中（宽 560×0.6=336，高 140）
        let countdown = &slots[0].rect;
        assert!((countdown.width() - 336.0).abs() < 0.01);
        assert!((countdown.height() - 140.0).abs() < 0.01);
        assert!((countdown.center().x - 960.0).abs() < 0.01);
        assert!((countdown.top() - 0.0).abs() < 0.01);
        // 一文：右侧居中，380×216，距右边缘 24
        let article = &slots[1].rect;
        assert!((article.width() - 380.0).abs() < 0.01);
        assert!((article.height() - 216.0).abs() < 0.01);
        assert!((article.right() - (1920.0 - 24.0)).abs() < 0.01);
        assert!((article.center().y - 540.0).abs() < 0.01);
        // 网络小新闻：左上角 (16, 16)，320×300
        let news = &slots[2].rect;
        assert_eq!(news.min, pos2(16.0, 16.0));
        assert_eq!(news.size(), Vec2::new(320.0, 300.0));
        // 悬浮球：右下角，直径 64，距右/下边缘各 24
        let ball = &slots[3].rect;
        assert_eq!(ball.size(), Vec2::splat(64.0));
        assert_eq!(ball.min, pos2(1832.0, 992.0));

        let overlaps = find_overlaps(&slots);
        assert!(overlaps.is_empty(), "默认布局不应重叠：{overlaps:?}");
    }

    #[test]
    fn news_in_article_area_is_detected() {
        let mut config = all_enabled();
        // 右中锚点会把新闻小窗放到一文窗口所在区域
        set_news(&mut config, "center-right", 0, 0);
        let slots = enabled_slots(&config, area());
        let overlaps = find_overlaps(&slots);
        assert!(
            overlaps.contains(&("一文".to_string(), "网络小新闻".to_string())),
            "应检测到一文与网络小新闻重叠：{overlaps:?}"
        );
    }

    #[test]
    fn news_center_anchor_alone_does_not_overlap_default_layout() {
        let mut config = all_enabled();
        // 居中的新闻小窗（[800, 390]–[1120, 690]）在默认布局中与其它组件均不相交
        set_news(&mut config, "center", 0, 0);
        let slots = enabled_slots(&config, area());
        assert!(
            find_overlaps(&slots).is_empty(),
            "居中新闻小窗不应与默认位置的组件重叠"
        );
    }

    #[test]
    fn ball_moved_to_article_area_is_detected() {
        let mut config = all_enabled();
        let ball = config
            .modules
            .get_mut("class_tools")
            .and_then(|value| value.get_mut("ball"))
            .and_then(Value::as_object_mut)
            .expect("默认配置应包含 ball 对象");
        ball.insert("x".to_string(), json!(1600.0));
        ball.insert("y".to_string(), json!(500.0));

        let slots = enabled_slots(&config, area());
        let overlaps = find_overlaps(&slots);
        assert!(
            overlaps.contains(&("一文".to_string(), "班级工具悬浮球".to_string())),
            "应检测到一文与悬浮球重叠：{overlaps:?}"
        );
    }

    #[test]
    fn disabled_modules_are_ignored() {
        // 默认配置中 news 与 class_tools 未启用
        let config = AppConfig::default();
        let slots = enabled_slots(&config, area());
        let ids: Vec<&str> = slots.iter().map(|slot| slot.id).collect();
        assert_eq!(ids, ["countdown", "article"]);
        assert!(find_overlaps(&slots).is_empty());
    }

    #[test]
    fn missing_or_invalid_fields_fall_back_without_panic() {
        let mut config = AppConfig::default();
        // 只剩启用标记：其余字段缺失
        config
            .modules
            .insert("countdown".to_string(), json!({ "enabled": true }));
        // 字段类型错误
        config.modules.insert(
            "article".to_string(),
            json!({ "enabled": true, "anchor": 5, "width": "宽" }),
        );
        // 模块配置不是对象：视为未启用
        config.modules.insert("news".to_string(), Value::Null);
        // 悬浮球尺寸类型错误、坐标缺失：回退默认尺寸与默认位置
        config.modules.insert(
            "class_tools".to_string(),
            json!({ "enabled": true, "ball": { "size": "大", "x": null, "y": 12.0 } }),
        );

        let slots = enabled_slots(&config, area());
        let ids: Vec<&str> = slots.iter().map(|slot| slot.id).collect();
        assert_eq!(ids, ["countdown", "article", "class_tools"]);

        // 倒计时按默认 top-center / 560×110 auto-fit 估算
        assert!((slots[0].rect.width() - 336.0).abs() < 0.01);
        assert!((slots[0].rect.center().x - 960.0).abs() < 0.01);
        // 一文按默认 center-right / -24,0 / 380×216 估算
        assert!((slots[1].rect.right() - (1920.0 - 24.0)).abs() < 0.01);
        assert!((slots[1].rect.height() - 216.0).abs() < 0.01);
        // 悬浮球只有 y 没有 x：取默认右下角位置与默认直径
        assert_eq!(slots[2].rect.size(), Vec2::splat(64.0));
        assert_eq!(slots[2].rect.min, pos2(1832.0, 992.0));

        // 空模块表不 panic 且没有组件
        let mut empty = AppConfig::default();
        empty.modules.clear();
        assert!(enabled_slots(&empty, area()).is_empty());
    }

    #[test]
    fn ball_with_explicit_coordinates_is_clamped_to_work_area() {
        let mut config = AppConfig::default();
        set_module_enabled(&mut config, "countdown", false);
        set_module_enabled(&mut config, "article", false);
        set_module_enabled(&mut config, "class_tools", true);
        let ball = config
            .modules
            .get_mut("class_tools")
            .and_then(|value| value.get_mut("ball"))
            .and_then(Value::as_object_mut)
            .expect("默认配置应包含 ball 对象");
        // 超出工作区右下角，应夹回工作区内；直径超范围应夹到 128
        ball.insert("size".to_string(), json!(500.0));
        ball.insert("x".to_string(), json!(5000.0));
        ball.insert("y".to_string(), json!(5000.0));

        let slots = enabled_slots(&config, area());
        let ball_rect = &slots[0].rect;
        assert_eq!(ball_rect.size(), Vec2::splat(128.0));
        assert_eq!(ball_rect.max, pos2(1920.0, 1080.0));
    }

    #[test]
    fn find_overlaps_ignores_touching_edges() {
        let slots = vec![
            WindowSlot {
                id: "a",
                name: "A",
                rect: Rect::from_min_size(pos2(0.0, 0.0), Vec2::new(100.0, 100.0)),
            },
            WindowSlot {
                id: "b",
                name: "B",
                rect: Rect::from_min_size(pos2(100.0, 0.0), Vec2::new(100.0, 100.0)),
            },
        ];
        assert!(find_overlaps(&slots).is_empty(), "贴边不计为重叠");

        // 即使重叠，名称对只按 slots 顺序返回一次
        let overlapped = vec![
            WindowSlot {
                id: "a",
                name: "A",
                rect: Rect::from_min_size(pos2(0.0, 0.0), Vec2::new(100.0, 100.0)),
            },
            WindowSlot {
                id: "b",
                name: "B",
                rect: Rect::from_min_size(pos2(50.0, 0.0), Vec2::new(100.0, 100.0)),
            },
        ];
        assert_eq!(
            find_overlaps(&overlapped),
            vec![("A".to_string(), "B".to_string())]
        );
    }
}
