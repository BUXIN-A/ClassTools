//! 通用控件：卡片分组、行标签、开关、胶囊下拉、数字步进、文本/颜色/字体选择与按钮。
//!
//! 所有控件统一使用 [`crate::core::theme`] 的配色与圆角，返回“是否有变化”，
//! 调用方据此决定写配置与请求重绘。按钮与页面标题也由这里统一提供，
//! 保证管理器各页面的自绘风格一致。

use egui::{
    Align2, Color32, CornerRadius, FontId, Margin, Rect, RichText, Sense, Stroke, StrokeKind, Ui,
    pos2, vec2,
};

use crate::core::theme;

/// 卡片式分组：标题 + 分隔线 + 内容。
///
/// 卡片使用 12 圆角、细描边与统一内边距；标题左侧带强调色短条。
/// 返回内容闭包的结果，便于在分组内直接取控件结果。
pub fn section<R>(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    let frame = egui::Frame::NONE
        .fill(theme::PANEL)
        .stroke(Stroke::new(1.0_f32, theme::BORDER))
        .corner_radius(CornerRadius::same(CARD_RADIUS))
        .inner_margin(Margin::symmetric(CARD_PADDING_X, CARD_PADDING_Y));

    frame
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            section_header(ui, title);
            add(ui)
        })
        .inner
}

/// 卡片标题行：左侧强调色短条 + 标题，下方细分隔线。
fn section_header(ui: &mut Ui, title: &str) {
    ui.horizontal(|ui| {
        let (rect, _) =
            ui.allocate_exact_size(vec2(ACCENT_BAR_WIDTH, ACCENT_BAR_HEIGHT), Sense::hover());
        ui.painter()
            .rect_filled(rect, CornerRadius::same(ACCENT_BAR_RADIUS), theme::ACCENT);
        ui.label(
            RichText::new(title)
                .strong()
                .size(SECTION_TITLE_SIZE)
                .color(theme::TEXT),
        );
    });
    ui.add_space(2.0);
    ui.separator();
    ui.add_space(SECTION_CONTENT_GAP);
}

/// 左侧标签（含说明）+ 右侧内容的一行。
pub fn labeled_row<R>(ui: &mut Ui, label: &str, hint: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_width(LABEL_WIDTH);
            ui.spacing_mut().item_spacing.y = LABEL_LINE_GAP;
            ui.label(RichText::new(label).color(theme::TEXT));
            if !hint.is_empty() {
                ui.label(RichText::new(hint).small().color(theme::TEXT_WEAK));
            }
        });
        ui.add_space(ROW_GAP);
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
    let (rect, mut response) =
        ui.allocate_exact_size(vec2(SWITCH_WIDTH, SWITCH_HEIGHT), Sense::click());
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }

    let progress = ui
        .ctx()
        .animate_bool_with_time(response.id, *value, SWITCH_ANIMATION);

    if ui.is_rect_visible(rect) {
        let hovered = response.hovered();
        let radius = CornerRadius::same((rect.height() * 0.5).round() as u8);
        // 轨道：开启为强调色（悬停提亮），关闭为描边色；外描边在悬停时泛强调色
        let track = if *value {
            if hovered {
                theme::ACCENT_HOVER
            } else {
                theme::ACCENT
            }
        } else if hovered {
            theme::CONTROL_HOVER
        } else {
            theme::BORDER
        };
        let outline = if hovered {
            theme::ACCENT
        } else if *value {
            theme::ACCENT_ACTIVE
        } else {
            theme::BORDER
        };
        let painter = ui.painter();
        painter.rect_filled(rect, radius, track);
        painter.rect_stroke(
            rect,
            radius,
            Stroke::new(1.0_f32, outline),
            StrokeKind::Inside,
        );

        // 滑块：先画向下偏移的柔和阴影，再画白色圆点
        let half = rect.height() * 0.5;
        let knob_radius = half - 3.0;
        let left = rect.left() + half;
        let right = rect.right() - half;
        let center = pos2(left + (right - left) * progress, rect.center().y);
        painter.circle_filled(
            center + vec2(0.0, 1.0),
            knob_radius,
            Color32::from_black_alpha(70),
        );
        painter.circle_filled(center, knob_radius, Color32::WHITE);
    }

    response.changed()
}

/// 胶囊风格下拉，返回选项是否变化。
pub fn chip_dropdown(ui: &mut Ui, id: &str, index: &mut usize, options: &[&str]) -> bool {
    let mut changed = false;
    let current = options.get(*index).copied().unwrap_or("未选择");

    let (rect, response) =
        ui.allocate_exact_size(vec2(CHIP_MIN_WIDTH, CHIP_HEIGHT), Sense::click());

    if ui.is_rect_visible(rect) {
        let radius = CornerRadius::same(CHIP_RADIUS);
        let hovered = response.hovered();
        let fill = if hovered {
            theme::CONTROL_HOVER
        } else {
            theme::CONTROL
        };
        let stroke = if hovered {
            theme::ACCENT
        } else {
            theme::BORDER
        };
        let painter = ui.painter();
        painter.rect_filled(rect, radius, fill);
        painter.rect_stroke(
            rect,
            radius,
            Stroke::new(1.0_f32, stroke),
            StrokeKind::Inside,
        );
        painter.text(
            pos2(rect.left() + CHIP_PADDING_X, rect.center().y),
            Align2::LEFT_CENTER,
            current,
            FontId::proportional(CHIP_TEXT_SIZE),
            theme::TEXT,
        );
        // 右侧下拉折角
        let center = pos2(rect.right() - CHIP_CHEVRON_INSET, rect.center().y);
        let chevron = Stroke::new(
            1.6_f32,
            if hovered {
                theme::TEXT
            } else {
                theme::TEXT_WEAK
            },
        );
        painter.line_segment(
            [center + vec2(-4.0, -2.0), center + vec2(0.0, 2.0)],
            chevron,
        );
        painter.line_segment([center + vec2(0.0, 2.0), center + vec2(4.0, -2.0)], chevron);
    }

    egui::Popup::menu(&response)
        .id(egui::Id::new(("chip_dropdown", id)))
        .gap(POPUP_GAP)
        .width(CHIP_MIN_WIDTH)
        .frame(popup_frame(ui, POPUP_PADDING))
        .show(|ui| {
            ui.spacing_mut().item_spacing.y = POPUP_ITEM_GAP;
            for (position, option) in options.iter().enumerate() {
                let selected = position == *index;
                if option_row(ui, option, selected) && !selected {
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
            .add(
                egui::TextEdit::singleline(value)
                    .desired_width(FIELD_WIDTH)
                    .margin(Margin::symmetric(FIELD_PADDING_X, FIELD_PADDING_Y)),
            )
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
        let (rect, response) =
            ui.allocate_exact_size(vec2(SWATCH_WIDTH, SWATCH_HEIGHT), Sense::click());

        if ui.is_rect_visible(rect) {
            let radius = CornerRadius::same(SWATCH_RADIUS);
            let hovered = response.hovered();
            let painter = ui.painter();
            painter.rect_filled(rect, radius, color);
            painter.rect_stroke(
                rect,
                radius,
                Stroke::new(
                    1.0_f32,
                    if hovered {
                        theme::ACCENT
                    } else {
                        theme::BORDER
                    },
                ),
                StrokeKind::Inside,
            );
            if hovered {
                // 悬停时在外侧加一圈柔和的强调色描边
                painter.rect_stroke(
                    rect.expand(2.0),
                    CornerRadius::same(SWATCH_RADIUS + 2),
                    Stroke::new(1.0_f32, theme::ACCENT.gamma_multiply(0.45)),
                    StrokeKind::Inside,
                );
            }
        }

        egui::Popup::menu(&response)
            .id(egui::Id::new(("color_field", label)))
            .gap(POPUP_GAP)
            .frame(popup_frame(ui, POPUP_PADDING))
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
            .width(FIELD_WIDTH)
            .height(FONT_LIST_HEIGHT)
            .show_ui(ui, |ui| {
                ui.spacing_mut().item_spacing.y = POPUP_ITEM_GAP;
                egui::ScrollArea::vertical()
                    .max_height(FONT_LIST_HEIGHT)
                    .show(ui, |ui| {
                        if option_row(ui, DEFAULT_FONT_LABEL, value.trim().is_empty())
                            && !value.is_empty()
                        {
                            value.clear();
                            changed = true;
                        }
                        for family in families {
                            if option_row(ui, family, value == family) {
                                *value = family.clone();
                                changed = true;
                            }
                        }
                    });
            });
    });

    changed
}

/// 主按钮：强调色填充 + 白色文字，用于页面的主要动作。
pub fn primary_button(ui: &mut Ui, text: &str) -> bool {
    styled_button(ui, text, ButtonKind::Primary)
}

/// 次要按钮：控件底色 + 细描边，悬停时描边转为强调色。
pub fn secondary_button(ui: &mut Ui, text: &str) -> bool {
    styled_button(ui, text, ButtonKind::Secondary)
}

/// 危险按钮：危险色填充 + 白色文字，用于不可撤销动作。
pub fn danger_button(ui: &mut Ui, text: &str) -> bool {
    styled_button(ui, text, ButtonKind::Danger)
}

/// 页面标题 + 副标题的统一排版（标题 20 号加粗，副标题小字弱化）。
pub fn page_header(ui: &mut Ui, title: &str, subtitle: &str) {
    ui.label(
        RichText::new(title)
            .size(PAGE_TITLE_SIZE)
            .strong()
            .color(theme::TEXT),
    );
    if !subtitle.is_empty() {
        ui.add_space(2.0);
        ui.label(
            RichText::new(subtitle)
                .size(PAGE_SUBTITLE_SIZE)
                .color(theme::TEXT_WEAK),
        );
    }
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

/// 按钮风格。
#[derive(Clone, Copy)]
enum ButtonKind {
    /// 主按钮。
    Primary,
    /// 次要按钮。
    Secondary,
    /// 危险按钮。
    Danger,
}

/// 按钮在静止 / 悬停 / 按下三种状态下的配色。
struct ButtonPalette {
    rest_fill: Color32,
    hover_fill: Color32,
    press_fill: Color32,
    rest_stroke: Stroke,
    hover_stroke: Stroke,
    press_stroke: Stroke,
    text: Color32,
}

impl ButtonPalette {
    /// 按风格取配色，全部来自主题常量。
    fn of(kind: ButtonKind) -> Self {
        match kind {
            ButtonKind::Primary => Self {
                rest_fill: theme::ACCENT,
                hover_fill: theme::ACCENT_HOVER,
                press_fill: theme::ACCENT_ACTIVE,
                rest_stroke: Stroke::NONE,
                hover_stroke: Stroke::NONE,
                press_stroke: Stroke::NONE,
                text: Color32::WHITE,
            },
            ButtonKind::Secondary => Self {
                rest_fill: theme::CONTROL,
                hover_fill: theme::CONTROL_HOVER,
                press_fill: theme::CONTROL_ACTIVE,
                rest_stroke: Stroke::new(1.0_f32, theme::BORDER),
                hover_stroke: Stroke::new(1.0_f32, theme::ACCENT),
                press_stroke: Stroke::new(1.0_f32, theme::ACCENT),
                text: theme::TEXT,
            },
            ButtonKind::Danger => Self {
                rest_fill: theme::DANGER,
                hover_fill: theme::DANGER_HOVER,
                press_fill: theme::DANGER_ACTIVE,
                rest_stroke: Stroke::NONE,
                hover_stroke: Stroke::NONE,
                press_stroke: Stroke::NONE,
                text: Color32::WHITE,
            },
        }
    }
}

/// 自绘风格按钮：用 `egui::Button` 承载交互与字号，配色在局部样式里覆写。
fn styled_button(ui: &mut Ui, text: &str, kind: ButtonKind) -> bool {
    let palette = ButtonPalette::of(kind);
    ui.scope(|ui| {
        ui.spacing_mut().button_padding = vec2(BUTTON_PADDING_X, BUTTON_PADDING_Y);
        let widgets = &mut ui.style_mut().visuals.widgets;
        let text_stroke = Stroke::new(1.0_f32, palette.text);
        widgets.inactive.weak_bg_fill = palette.rest_fill;
        widgets.inactive.bg_stroke = palette.rest_stroke;
        widgets.inactive.fg_stroke = text_stroke;
        widgets.hovered.weak_bg_fill = palette.hover_fill;
        widgets.hovered.bg_stroke = palette.hover_stroke;
        widgets.hovered.fg_stroke = text_stroke;
        widgets.active.weak_bg_fill = palette.press_fill;
        widgets.active.bg_stroke = palette.press_stroke;
        widgets.active.fg_stroke = text_stroke;
        widgets.open.weak_bg_fill = palette.hover_fill;
        widgets.open.bg_stroke = palette.hover_stroke;
        widgets.open.fg_stroke = text_stroke;

        ui.add(
            egui::Button::new(RichText::new(text))
                .corner_radius(CornerRadius::same(BUTTON_RADIUS))
                .min_size(vec2(0.0, BUTTON_HEIGHT)),
        )
        .clicked()
    })
    .inner
}

/// 弹层选项行：选中项用强调色浅底 + 左侧短条，悬停项用悬停底色。
///
/// 返回是否被点击。
fn option_row(ui: &mut Ui, text: &str, selected: bool) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), OPTION_HEIGHT), Sense::click());
    if ui.is_rect_visible(rect) {
        let radius = CornerRadius::same(OPTION_RADIUS);
        let painter = ui.painter();
        if selected {
            painter.rect_filled(rect, radius, theme::ACCENT.gamma_multiply(0.28));
            let bar = Rect::from_center_size(
                pos2(rect.left() + OPTION_BAR_INSET, rect.center().y),
                vec2(OPTION_BAR_WIDTH, OPTION_BAR_HEIGHT),
            );
            painter.rect_filled(bar, CornerRadius::same(2), theme::ACCENT);
        } else if response.hovered() {
            painter.rect_filled(rect, radius, theme::HOVER);
        }
        painter.text(
            pos2(rect.left() + OPTION_PADDING_X, rect.center().y),
            Align2::LEFT_CENTER,
            text,
            FontId::proportional(OPTION_TEXT_SIZE),
            theme::TEXT,
        );
    }
    response.clicked()
}

/// 构造圆角弹层外框（底色、描边、阴影沿用全局弹层样式）。
fn popup_frame(ui: &Ui, padding: i8) -> egui::Frame {
    egui::Frame::popup(ui.style()).inner_margin(Margin::same(padding))
}

/// 标签列宽度。
const LABEL_WIDTH: f32 = 180.0;
/// 标签与内容之间的额外间距。
const ROW_GAP: f32 = 12.0;
/// 标签与说明文字的行间距。
const LABEL_LINE_GAP: f32 = 2.0;
/// 卡片圆角。
const CARD_RADIUS: u8 = 12;
/// 卡片水平内边距。
const CARD_PADDING_X: i8 = 16;
/// 卡片垂直内边距。
const CARD_PADDING_Y: i8 = 14;
/// 标题左侧强调色短条宽度。
const ACCENT_BAR_WIDTH: f32 = 3.0;
/// 标题左侧强调色短条高度。
const ACCENT_BAR_HEIGHT: f32 = 14.0;
/// 标题左侧强调色短条圆角。
const ACCENT_BAR_RADIUS: u8 = 2;
/// 卡片标题字号。
const SECTION_TITLE_SIZE: f32 = 14.0;
/// 标题分隔线与内容之间的间距。
const SECTION_CONTENT_GAP: f32 = 10.0;
/// 开关尺寸。
const SWITCH_WIDTH: f32 = 42.0;
/// 开关高度。
const SWITCH_HEIGHT: f32 = 22.0;
/// 开关动画时长（秒）。
const SWITCH_ANIMATION: f32 = 0.12;
/// 胶囊下拉最小宽度。
const CHIP_MIN_WIDTH: f32 = 120.0;
/// 胶囊下拉高度。
const CHIP_HEIGHT: f32 = 28.0;
/// 胶囊下拉圆角。
const CHIP_RADIUS: u8 = 14;
/// 胶囊下拉文字字号。
const CHIP_TEXT_SIZE: f32 = 13.0;
/// 胶囊下拉文字左侧内边距。
const CHIP_PADDING_X: f32 = 12.0;
/// 胶囊下拉折角距右边缘的缩进。
const CHIP_CHEVRON_INSET: f32 = 14.0;
/// 弹层内边距。
const POPUP_PADDING: i8 = 6;
/// 弹层与触发控件之间的间距。
const POPUP_GAP: f32 = 4.0;
/// 弹层选项行间距。
const POPUP_ITEM_GAP: f32 = 2.0;
/// 弹层选项行高度。
const OPTION_HEIGHT: f32 = 28.0;
/// 弹层选项行圆角。
const OPTION_RADIUS: u8 = 6;
/// 弹层选项文字字号。
const OPTION_TEXT_SIZE: f32 = 13.0;
/// 弹层选项文字左侧内边距。
const OPTION_PADDING_X: f32 = 14.0;
/// 选中项左侧短条距行左边缘的距离。
const OPTION_BAR_INSET: f32 = 6.0;
/// 选中项左侧短条宽度。
const OPTION_BAR_WIDTH: f32 = 3.0;
/// 选中项左侧短条高度。
const OPTION_BAR_HEIGHT: f32 = 14.0;
/// 文本 / 字体字段宽度。
const FIELD_WIDTH: f32 = 240.0;
/// 文本输入框水平内边距。
const FIELD_PADDING_X: i8 = 8;
/// 文本输入框垂直内边距。
const FIELD_PADDING_Y: i8 = 5;
/// 字体列表最大高度。
const FONT_LIST_HEIGHT: f32 = 240.0;
/// 颜色色块宽度。
const SWATCH_WIDTH: f32 = 64.0;
/// 颜色色块高度。
const SWATCH_HEIGHT: f32 = 24.0;
/// 颜色色块圆角。
const SWATCH_RADIUS: u8 = 6;
/// 按钮圆角。
const BUTTON_RADIUS: u8 = 8;
/// 按钮最小高度。
const BUTTON_HEIGHT: f32 = 30.0;
/// 按钮水平内边距。
const BUTTON_PADDING_X: f32 = 14.0;
/// 按钮垂直内边距。
const BUTTON_PADDING_Y: f32 = 7.0;
/// 页面标题字号。
const PAGE_TITLE_SIZE: f32 = 20.0;
/// 页面副标题字号。
const PAGE_SUBTITLE_SIZE: f32 = 12.5;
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

    /// 新增按钮与页面标题可以正常绘制（不做像素断言）。
    #[test]
    fn renders_buttons_and_page_header() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut clicked = (false, false, false);
        let mut ran = false;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                page_header(ui, "标题", "副标题");
                clicked = (
                    primary_button(ui, "主要"),
                    secondary_button(ui, "次要"),
                    danger_button(ui, "危险"),
                );
                // 无副标题时只绘制标题
                page_header(ui, "仅标题", "");
            });
            ran = true;
        });
        assert!(ran);
        assert_eq!(clicked, (false, false, false));
    }
}
