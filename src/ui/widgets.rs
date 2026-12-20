//! 通用控件：卡片分组、行标签、开关、胶囊下拉、数字步进、文本/颜色/字体选择。
//!
//! 所有控件统一使用 [`crate::core::theme`] 的配色与圆角，返回“是否有变化”，
//! 调用方据此决定写配置与请求重绘。

use egui::{Color32, CornerRadius, RichText, Stroke, StrokeKind, Ui};

use crate::core::theme;

/// 卡片式分组：标题 + 分隔线 + 内容。
///
/// 返回内容闭包的结果，便于在分组内直接取控件结果。
pub fn section<R>(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    let frame = egui::Frame::NONE
        .fill(theme::PANEL)
        .stroke(Stroke::new(1.0_f32, theme::BORDER))
        .corner_radius(CornerRadius::same(theme::CORNER_RADIUS))
        .inner_margin(egui::Margin::same(14));

    frame
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(title).strong().color(theme::TEXT));
            ui.add_space(4.0);
            ui.separator();
            ui.add_space(6.0);
            add(ui)
        })
        .inner
}

/// 左侧标签（含说明）+ 右侧内容的一行。
pub fn labeled_row<R>(ui: &mut Ui, label: &str, hint: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_width(LABEL_WIDTH);
            ui.label(RichText::new(label).color(theme::TEXT));
            if !hint.is_empty() {
                ui.label(RichText::new(hint).small().color(theme::TEXT_WEAK));
            }
        });
        ui.add_space(8.0);
        add(ui)
    })
    .inner
}

/// 标签行 + 胶囊开关，返回是否切换。
pub fn toggle_row(ui: &mut Ui, label: &str, hint: &str, value: &mut bool) -> bool {
    let mut changed = false;
    labeled_row(ui, label, hint, |ui| {
        changed = switch(ui, value);
    });
    changed
}

/// 胶囊开关本体。
pub fn switch(ui: &mut Ui, value: &mut bool) -> bool {
    let (rect, mut response) = ui.allocate_exact_size(
        egui::vec2(SWITCH_WIDTH, SWITCH_HEIGHT),
        egui::Sense::click(),
    );
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }

    let progress = ui
        .ctx()
        .animate_bool_with_time(response.id, *value, SWITCH_ANIMATION);

    if ui.is_rect_visible(rect) {
        let track_color = if *value { theme::ACCENT } else { theme::BORDER };
        let radius = rect.height() * 0.5;
        ui.painter()
            .rect_filled(rect, CornerRadius::same(radius as u8), track_color);

        let knob_radius = radius - 3.0;
        let left = rect.left() + radius;
        let right = rect.right() - radius;
        let center_x = left + (right - left) * progress;
        ui.painter().circle_filled(
            egui::pos2(center_x, rect.center().y),
            knob_radius,
            Color32::WHITE,
        );
    }

    response.changed()
}

/// 胶囊风格下拉，返回选项是否变化。
pub fn chip_dropdown(ui: &mut Ui, id: &str, index: &mut usize, options: &[&str]) -> bool {
    let mut changed = false;
    let current = options.get(*index).copied().unwrap_or("未选择");

    let response = ui.add(
        egui::Button::new(RichText::new(current).color(theme::TEXT))
            .fill(theme::HOVER)
            .min_size(egui::vec2(CHIP_MIN_WIDTH, CHIP_HEIGHT))
            .corner_radius(CornerRadius::same(CHIP_RADIUS)),
    );

    egui::Popup::menu(&response)
        .id(egui::Id::new(("chip_dropdown", id)))
        .show(|ui| {
            ui.set_min_width(CHIP_MIN_WIDTH);
            for (position, option) in options.iter().enumerate() {
                if ui.selectable_label(position == *index, *option).clicked() && position != *index
                {
                    *index = position;
                    changed = true;
                }
            }
        });

    changed
}

/// 数字步进（可拖动也可点击箭头），返回是否有变化。
pub fn number_field(ui: &mut Ui, id: &str, value: &mut i32, min: i32, max: i32, step: i32) -> bool {
    let mut changed = false;
    ui.push_id(id, |ui| {
        let response = ui.add(
            egui::DragValue::new(value)
                .speed(f64::from(step.max(1)))
                .range(min..=max),
        );
        changed = response.changed();
    });
    changed
}

/// 单行文本输入，返回是否有变化。
pub fn text_field(ui: &mut Ui, label: &str, value: &mut String) -> bool {
    let mut changed = false;
    labeled_row(ui, label, "", |ui| {
        changed = ui
            .add(egui::TextEdit::singleline(value).desired_width(240.0))
            .changed();
    });
    changed
}

/// 颜色选择：显示色块，点击展开取色器，输出 `#RRGGBB`。
pub fn color_field(ui: &mut Ui, label: &str, value: &mut String) -> bool {
    let mut changed = false;
    let hint = format!("当前 {value}");
    labeled_row(ui, label, &hint, |ui| {
        let mut color = parse_color(value);
        let (rect, response) = ui.allocate_exact_size(egui::vec2(64.0, 22.0), egui::Sense::click());

        if ui.is_rect_visible(rect) {
            let radius = CornerRadius::same(6);
            ui.painter().rect_filled(rect, radius, color);
            ui.painter().rect_stroke(
                rect,
                radius,
                Stroke::new(1.0_f32, theme::BORDER),
                StrokeKind::Inside,
            );
        }

        egui::Popup::menu(&response)
            .id(egui::Id::new(("color_field", label)))
            .show(|ui| {
                if egui::color_picker::color_picker_color32(
                    ui,
                    &mut color,
                    egui::color_picker::Alpha::Opaque,
                ) {
                    *value = color_to_hex(color);
                    changed = true;
                }
            });
    });
    changed
}

/// 字体选择：可滚动下拉，空字符串表示系统默认字体。
pub fn font_field(ui: &mut Ui, label: &str, value: &mut String, families: &[String]) -> bool {
    let mut changed = false;
    let current = if value.trim().is_empty() {
        DEFAULT_FONT_LABEL.to_string()
    } else {
        value.clone()
    };

    labeled_row(ui, label, "留空表示系统默认字体", |ui| {
        egui::ComboBox::from_id_salt(("font_field", label))
            .selected_text(current)
            .width(240.0)
            .show_ui(ui, |ui| {
                ui.set_min_width(240.0);
                egui::ScrollArea::vertical()
                    .max_height(240.0)
                    .show(ui, |ui| {
                        if ui
                            .selectable_label(value.trim().is_empty(), DEFAULT_FONT_LABEL)
                            .clicked()
                            && !value.is_empty()
                        {
                            value.clear();
                            changed = true;
                        }
                        for family in families {
                            if ui.selectable_label(value == family, family).clicked() {
                                *value = family.clone();
                                changed = true;
                            }
                        }
                    });
            });
    });

    changed
}

/// `#RRGGBB` 文本 → 颜色，非法值回退灰色。
pub fn parse_color(text: &str) -> Color32 {
    let hex = text.trim().trim_start_matches('#');
    // 长度与 ASCII 检查同时保证下面的字节切片落在字符边界上
    if hex.len() != 6 || !hex.is_ascii() {
        return theme::TEXT;
    }
    let parse = |range: std::ops::Range<usize>| u8::from_str_radix(&hex[range], 16).ok();
    match (parse(0..2), parse(2..4), parse(4..6)) {
        (Some(r), Some(g), Some(b)) => Color32::from_rgb(r, g, b),
        _ => theme::TEXT,
    }
}

/// 颜色 → `#RRGGBB` 文本。
pub fn color_to_hex(color: Color32) -> String {
    format!("#{:02X}{:02X}{:02X}", color.r(), color.g(), color.b())
}

/// 标签列宽度。
const LABEL_WIDTH: f32 = 180.0;
/// 开关尺寸。
const SWITCH_WIDTH: f32 = 40.0;
/// 开关高度。
const SWITCH_HEIGHT: f32 = 22.0;
/// 开关动画时长（秒）。
const SWITCH_ANIMATION: f32 = 0.12;
/// 胶囊下拉最小宽度。
const CHIP_MIN_WIDTH: f32 = 120.0;
/// 胶囊下拉高度。
const CHIP_HEIGHT: f32 = 26.0;
/// 胶囊下拉圆角。
const CHIP_RADIUS: u8 = 13;
/// 系统默认字体的显示文本。
const DEFAULT_FONT_LABEL: &str = "系统默认";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_color_accepts_hex_text() {
        assert_eq!(parse_color("#FF8000"), Color32::from_rgb(255, 128, 0));
        assert_eq!(parse_color("ff8000"), Color32::from_rgb(255, 128, 0));
        // 非法值回退到默认可读文字色
        assert_eq!(parse_color("绿色"), theme::TEXT);
        assert_eq!(parse_color("#FFF"), theme::TEXT);
    }

    #[test]
    fn color_to_hex_uses_uppercase() {
        assert_eq!(color_to_hex(Color32::from_rgb(0x14, 0x14, 0x1E)), "#14141E");
        // 往返一致
        let text = "#20463A";
        assert_eq!(color_to_hex(parse_color(text)), text);
    }
}
