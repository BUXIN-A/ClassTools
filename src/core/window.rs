//! 窗口定位工具：九宫格锚点、主屏工作区与边界约束。

use egui::{Pos2, Rect, Vec2, pos2};
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETWORKAREA, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};

/// 获取主显示器工作区（**物理像素**）。
///
/// egui 使用逻辑像素，调用方需按 `pixels_per_point` 换算后使用。
pub fn primary_work_area() -> Rect {
    let mut rect = RECT::default();
    // SAFETY: `rect` 指向栈上的有效 RECT，系统只写入该结构；不使用其他全局状态。
    let result = unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(std::ptr::addr_of_mut!(rect).cast::<core::ffi::c_void>()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    if result.is_err() {
        // 兜底：常见分辨率，避免调用方拿到零尺寸区域
        return Rect::from_min_size(Pos2::ZERO, Vec2::new(1920.0, 1080.0));
    }
    Rect::from_min_max(
        pos2(rect.left as f32, rect.top as f32),
        pos2(rect.right as f32, rect.bottom as f32),
    )
}

/// 按九宫格锚点计算窗口左上角位置。
///
/// 支持 `top-left` / `top-center` / `top-right` / `center-left` / `center` /
/// `center-right` / `bottom-left` / `bottom-center` / `bottom-right`，
/// 未知取值按 `center` 处理。`offset` 为相对锚点的像素偏移。
pub fn anchor_pos(anchor: &str, offset: (i32, i32), size: Vec2, work_area: Rect) -> Pos2 {
    let (vertical, horizontal) = match anchor {
        "top-left" => (0, 0),
        "top-center" => (0, 1),
        "top-right" => (0, 2),
        "center-left" => (1, 0),
        "center" => (1, 1),
        "center-right" => (1, 2),
        "bottom-left" => (2, 0),
        "bottom-center" => (2, 1),
        "bottom-right" => (2, 2),
        _ => (1, 1),
    };

    let x = match horizontal {
        0 => work_area.left(),
        2 => work_area.right() - size.x,
        _ => work_area.center().x - size.x * 0.5,
    };
    let y = match vertical {
        0 => work_area.top(),
        2 => work_area.bottom() - size.y,
        _ => work_area.center().y - size.y * 0.5,
    };

    pos2(x + offset.0 as f32, y + offset.1 as f32)
}

/// 把窗口位置限制在工作区内（窗口大于工作区时贴左上角）。
pub fn clamp_to_work_area(pos: Pos2, size: Vec2, work_area: Rect) -> Pos2 {
    let max_x = (work_area.right() - size.x).max(work_area.left());
    let max_y = (work_area.bottom() - size.y).max(work_area.top());
    pos2(
        pos.x.clamp(work_area.left(), max_x),
        pos.y.clamp(work_area.top(), max_y),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area() -> Rect {
        Rect::from_min_max(pos2(0.0, 0.0), pos2(1000.0, 800.0))
    }

    #[test]
    fn anchors_place_window_in_nine_positions() {
        let size = Vec2::new(200.0, 100.0);
        assert_eq!(anchor_pos("top-left", (0, 0), size, area()), pos2(0.0, 0.0));
        assert_eq!(
            anchor_pos("top-center", (0, 0), size, area()),
            pos2(400.0, 0.0)
        );
        assert_eq!(
            anchor_pos("top-right", (0, 0), size, area()),
            pos2(800.0, 0.0)
        );
        assert_eq!(
            anchor_pos("center-left", (0, 0), size, area()),
            pos2(0.0, 350.0)
        );
        assert_eq!(
            anchor_pos("center", (0, 0), size, area()),
            pos2(400.0, 350.0)
        );
        assert_eq!(
            anchor_pos("center-right", (0, 0), size, area()),
            pos2(800.0, 350.0)
        );
        assert_eq!(
            anchor_pos("bottom-left", (0, 0), size, area()),
            pos2(0.0, 700.0)
        );
        assert_eq!(
            anchor_pos("bottom-center", (0, 0), size, area()),
            pos2(400.0, 700.0)
        );
        assert_eq!(
            anchor_pos("bottom-right", (0, 0), size, area()),
            pos2(800.0, 700.0)
        );
    }

    #[test]
    fn unknown_anchor_falls_back_to_center() {
        let size = Vec2::new(200.0, 100.0);
        assert_eq!(
            anchor_pos("diagonal", (0, 0), size, area()),
            anchor_pos("center", (0, 0), size, area())
        );
    }

    #[test]
    fn offset_is_applied() {
        let size = Vec2::new(200.0, 100.0);
        assert_eq!(
            anchor_pos("top-left", (-10, 12), size, area()),
            pos2(-10.0, 12.0)
        );
    }

    #[test]
    fn clamp_keeps_window_inside_work_area() {
        let size = Vec2::new(200.0, 100.0);
        assert_eq!(
            clamp_to_work_area(pos2(-50.0, -50.0), size, area()),
            pos2(0.0, 0.0)
        );
        assert_eq!(
            clamp_to_work_area(pos2(5000.0, 5000.0), size, area()),
            pos2(800.0, 700.0)
        );
        assert_eq!(
            clamp_to_work_area(pos2(100.0, 100.0), size, area()),
            pos2(100.0, 100.0)
        );
    }
}
