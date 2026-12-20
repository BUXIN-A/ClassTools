//! schema 驱动的配置表单。
//!
//! schema 为 JSON 对象，`items` 数组中的每一项描述一个配置项：
//!
//! ```json
//! {
//!   "items": [
//!     { "type": "bool", "key": "enabled", "label": "启用", "default": true },
//!     { "type": "int", "key": "refresh", "label": "刷新间隔", "default": 60, "min": 5, "max": 3600, "step": 5 },
//!     { "type": "choice", "key": "source", "label": "来源", "default": "local",
//!       "options": [ { "value": "local", "label": "仅本地" }, { "value": "network", "label": "仅网络" } ] },
//!     { "type": "dayRangeList", "key": "ranges", "label": "星期时段", "max": 7 }
//!   ]
//! }
//! ```
//!
//! `dayRangeList` 的值为数组，每项 `{ "start": 1, "end": 7 }`（1 = 周一 … 7 = 周日）；
//! `max` 为允许的最大行数，0 或缺省表示不限。

use serde_json::{Map, Value, json};

use super::widgets;

/// 星期名称，索引 0 表示周一。
const WEEK_DAYS: [&str; 7] = ["周一", "周二", "周三", "周四", "周五", "周六", "周日"];

/// 按 schema 绘制表单并写回 `cfg`，返回是否有变更。
pub fn schema_form(ui: &mut egui::Ui, schema: &Value, cfg: &mut Value) -> bool {
    if !cfg.is_object() {
        *cfg = Value::Object(Map::new());
    }
    let Some(items) = schema.get("items").and_then(Value::as_array) else {
        log::warn!("schema 缺少 items 数组，已跳过表单");
        return false;
    };

    let mut changed = false;
    for item in items {
        let Some(key) = item.get("key").and_then(Value::as_str) else {
            log::warn!("schema 配置项缺少 key，已跳过");
            continue;
        };
        let label = item.get("label").and_then(Value::as_str).unwrap_or(key);
        let hint = item.get("hint").and_then(Value::as_str).unwrap_or("");
        let kind = item.get("type").and_then(Value::as_str).unwrap_or("bool");
        let default = item.get("default").cloned().unwrap_or(Value::Null);
        let entry = entry_of(cfg, key, default);

        match kind {
            "bool" => changed |= bool_item(ui, entry, label, hint),
            "int" => changed |= int_item(ui, entry, item, label, hint),
            "choice" => changed |= choice_item(ui, entry, item, label, hint),
            "dayRangeList" => changed |= day_range_item(ui, entry, item, label, hint),
            other => log::warn!("schema 配置项 {key} 类型“{other}”未知，已跳过"),
        }
    }
    changed
}

/// 布尔项。
fn bool_item(ui: &mut egui::Ui, entry: &mut Value, label: &str, hint: &str) -> bool {
    let mut value = entry.as_bool().unwrap_or(false);
    if widgets::toggle_row(ui, label, hint, &mut value) {
        *entry = Value::Bool(value);
        return true;
    }
    false
}

/// 整数项。
fn int_item(ui: &mut egui::Ui, entry: &mut Value, item: &Value, label: &str, hint: &str) -> bool {
    let min = int_at(item, "min").unwrap_or(0) as i32;
    let max = int_at(item, "max").unwrap_or(1_000_000) as i32;
    let step = int_at(item, "step").unwrap_or(1).max(1) as i32;
    let mut value = entry.as_i64().unwrap_or(i64::from(min)) as i32;

    let mut changed = false;
    widgets::labeled_row(ui, label, hint, |ui| {
        changed = widgets::number_field(ui, label, &mut value, min, max, step);
    });
    if changed {
        *entry = json!(value);
    }
    changed
}

/// 枚举项：值写入字符串，界面显示中文标签。
fn choice_item(
    ui: &mut egui::Ui,
    entry: &mut Value,
    item: &Value,
    label: &str,
    hint: &str,
) -> bool {
    let options = choice_options(item);
    if options.is_empty() {
        log::warn!("schema 配置项 {label} 缺少 options，已跳过");
        return false;
    }

    let values: Vec<&str> = options.iter().map(|(value, _)| value.as_str()).collect();
    let labels: Vec<&str> = options.iter().map(|(_, text)| text.as_str()).collect();
    let current = entry.as_str().unwrap_or_default();
    let mut index = values
        .iter()
        .position(|value| *value == current)
        .unwrap_or(0);

    let mut changed = false;
    widgets::labeled_row(ui, label, hint, |ui| {
        changed = widgets::chip_dropdown(ui, label, &mut index, &labels);
    });
    if changed {
        *entry = Value::String(values[index].to_string());
    }
    changed
}

/// 星期时段列表：每行“起始日 — 结束日”，支持增删行。
fn day_range_item(
    ui: &mut egui::Ui,
    entry: &mut Value,
    item: &Value,
    label: &str,
    hint: &str,
) -> bool {
    if !entry.is_array() {
        *entry = Value::Array(Vec::new());
    }
    let Some(rows) = entry.as_array_mut() else {
        return false;
    };
    let max_rows = int_at(item, "max").unwrap_or(0).max(0) as usize;

    let mut changed = false;
    ui.label(egui::RichText::new(label).color(crate::core::theme::TEXT));
    if !hint.is_empty() {
        ui.label(
            egui::RichText::new(hint)
                .small()
                .color(crate::core::theme::TEXT_WEAK),
        );
    }
    ui.add_space(4.0);

    let mut remove_at: Option<usize> = None;
    for (row_index, row) in rows.iter_mut().enumerate() {
        if !row.is_object() {
            *row = json!({ "start": 1, "end": 1 });
            changed = true;
        }
        let start = int_at(row, "start").unwrap_or(1).clamp(1, 7) as usize;
        let end = int_at(row, "end").unwrap_or(1).clamp(1, 7) as usize;
        let mut start_index = start - 1;
        let mut end_index = end - 1;

        ui.horizontal(|ui| {
            ui.label(format!("时段 {}", row_index + 1));
            let start_id = format!("{label}_start_{row_index}");
            if widgets::chip_dropdown(ui, &start_id, &mut start_index, &WEEK_DAYS) {
                changed = true;
            }
            ui.label("至");
            let end_id = format!("{label}_end_{row_index}");
            if widgets::chip_dropdown(ui, &end_id, &mut end_index, &WEEK_DAYS) {
                changed = true;
            }
            if ui.button("删除").clicked() {
                remove_at = Some(row_index);
            }
        });

        if start_index + 1 != start {
            row["start"] = json!(start_index + 1);
            changed = true;
        }
        if end_index + 1 != end {
            row["end"] = json!(end_index + 1);
            changed = true;
        }
    }

    if let Some(index) = remove_at {
        rows.remove(index);
        changed = true;
    }

    if max_rows == 0 || rows.len() < max_rows {
        if ui.button("添加时段").clicked() {
            rows.push(json!({ "start": 1, "end": 1 }));
            changed = true;
        }
    } else {
        ui.label(
            egui::RichText::new(format!("最多 {max_rows} 个时段"))
                .small()
                .color(crate::core::theme::TEXT_WEAK),
        );
    }

    changed
}

/// 取得（必要时创建）配置项，缺失时写入默认值。
fn entry_of<'a>(cfg: &'a mut Value, key: &str, default: Value) -> &'a mut Value {
    if !cfg.is_object() {
        *cfg = Value::Object(Map::new());
    }
    cfg.as_object_mut()
        .expect("上方已保证为对象")
        .entry(key.to_string())
        .or_insert(default)
}

/// 读取 JSON 中的整数字段（兼容浮点写法）。
fn int_at(node: &Value, key: &str) -> Option<i64> {
    let value = node.get(key)?;
    if let Some(number) = value.as_i64() {
        return Some(number);
    }
    if let Some(number) = value.as_u64() {
        return Some(number as i64);
    }
    value.as_f64().map(|number| number as i64)
}

/// 解析选项：兼容字符串数组与 `{ value, label }` 对象数组。
fn choice_options(item: &Value) -> Vec<(String, String)> {
    let Some(options) = item.get("options").and_then(Value::as_array) else {
        return Vec::new();
    };
    options
        .iter()
        .filter_map(|option| {
            if let Some(text) = option.as_str() {
                return Some((text.to_string(), text.to_string()));
            }
            let value = option.get("value").and_then(Value::as_str)?;
            let label = option.get("label").and_then(Value::as_str).unwrap_or(value);
            Some((value.to_string(), label.to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_of_creates_missing_items() {
        let mut cfg = json!({ "enabled": false });
        let entry = entry_of(&mut cfg, "refresh", json!(60));
        assert_eq!(*entry, json!(60));
        assert_eq!(cfg["refresh"], json!(60));
        // 已存在时不覆盖
        let entry = entry_of(&mut cfg, "enabled", json!(true));
        assert_eq!(*entry, json!(false));
    }

    #[test]
    fn choice_options_supports_strings_and_objects() {
        let item = json!({ "options": ["a", { "value": "b", "label": "乙" }, { "value": "c" }] });
        assert_eq!(
            choice_options(&item),
            vec![
                ("a".to_string(), "a".to_string()),
                ("b".to_string(), "乙".to_string()),
                ("c".to_string(), "c".to_string()),
            ]
        );
        assert!(choice_options(&json!({})).is_empty());
    }

    #[test]
    fn int_at_accepts_numbers() {
        let node = json!({ "a": 3, "b": 2.7, "c": "x" });
        assert_eq!(int_at(&node, "a"), Some(3));
        assert_eq!(int_at(&node, "b"), Some(2));
        assert_eq!(int_at(&node, "c"), None);
        assert_eq!(int_at(&node, "missing"), None);
    }
}
