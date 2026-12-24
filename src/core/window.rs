//! 窗口工具：九宫格锚点、主屏工作区、边界约束与圆角窗口区域。

use std::cell::{Cell, RefCell};

use egui::{Context, Pos2, Rect, Vec2, pos2};
use windows::Win32::Foundation::{HANDLE, HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{CreateRoundRectRgn, DeleteObject, SetWindowRgn};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetCursorPos, GetPropW, GetWindowRect, GetWindowThreadProcessId, SPI_GETWORKAREA,
    SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetPropW,
    SetWindowPos, SystemParametersInfoW,
};
use windows::core::{HSTRING, PCWSTR, w};

/// 窗口属性名：记录已应用到该窗口的区域半径 + 1（1 表示已清除为方角）。
///
/// 用于识别“系统复用了同一数值的新 HWND”：新建窗口没有该属性，
/// 缓存命中时会重新设置区域，避免关闭再打开浮窗后圆角丢失。
const REGION_PROP: PCWSTR = w!("ClassTools.RoundedRegion");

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

/// 对标题为 `title` 的本进程浮窗应用圆角窗口区域（Win32 `SetWindowRgn`）。
///
/// egui/wgpu 的透明浮窗在 DX12/Vulkan 表面不支持透明合成，圆角外会呈现黑底；
/// 这里用窗口区域裁掉圆角外像素，让桌面直接透出，不依赖 GPU 透明。
///
/// - 按 `title` 查找窗口并校验进程 id；首帧窗口未就绪时静默返回，下一帧自动重试；
/// - `radius_points <= 0.5` 时清除区域（方角）；
/// - 半径按 `pixels_per_point` 换算为物理像素，并夹在 `0..=min(w, h) / 2`；
/// - 同一窗口的尺寸与半径未变化时直接返回，不重复调用系统接口。
pub fn apply_rounded_region(ctx: &Context, title: &str, radius_points: f32) {
    let Some(hwnd) = find_own_window(title) else {
        return;
    };
    let mut rect = RECT::default();
    // SAFETY: `rect` 指向栈上的有效 RECT，系统只写入该结构。
    if unsafe { GetWindowRect(hwnd, std::ptr::addr_of_mut!(rect)) }.is_err() {
        return;
    }
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    let params = region_params(radius_points, ctx.pixels_per_point(), width, height);
    let radius = params.map_or(0, |(_, _, ellipse_w, _)| ellipse_w / 2);
    let state = RegionState {
        hwnd: hwnd.0 as isize,
        width,
        height,
        radius,
    };
    if is_applied(hwnd, state) {
        return;
    }

    let ok = match params {
        Some((right, bottom, ellipse_w, ellipse_h)) => {
            apply_region(hwnd, right, bottom, ellipse_w, ellipse_h)
        }
        None => clear_region(hwnd),
    };
    if ok {
        mark_applied(hwnd, state);
    } else if !FAILURE_LOGGED.with(|logged| logged.replace(true)) {
        log::debug!("应用圆角窗口区域失败（{title}，{width}x{height}，半径 {radius}px）");
    }
}

/// 清除标题为 `title` 的本进程窗口的圆角区域（恢复方角），备用接口。
pub fn clear_rounded_region(title: &str) {
    let Some(hwnd) = find_own_window(title) else {
        return;
    };
    let key = hwnd.0 as isize;
    REGIONS.with(|regions| regions.borrow_mut().retain(|entry| entry.hwnd != key));
    if clear_region(hwnd) {
        set_marker(hwnd, 0);
    }
}

/// 计算 `CreateRoundRectRgn` 参数：窗口尺寸为物理像素，`radius_points` 为逻辑像素。
///
/// 返回 `(right, bottom, 椭圆宽, 椭圆高)`；半径换算后小于 1 像素或尺寸无效时返回
/// `None`（按方角处理）。半径夹在 `0..=min(width, height) / 2`。
fn region_params(
    radius_points: f32,
    ppp: f32,
    width: i32,
    height: i32,
) -> Option<(i32, i32, i32, i32)> {
    if radius_points <= 0.5 || width <= 0 || height <= 0 || !ppp.is_finite() || ppp <= 0.0 {
        return None;
    }
    let max_radius = width.min(height) / 2;
    if max_radius <= 0 {
        return None;
    }
    let radius = (radius_points * ppp).round() as i32;
    let radius = radius.clamp(0, max_radius);
    if radius <= 0 {
        return None;
    }
    Some((width + 1, height + 1, radius * 2, radius * 2))
}

/// 单个窗口最近一次成功设置的区域状态；`radius == 0` 表示无区域（方角）。
#[derive(Clone, Copy, PartialEq, Eq)]
struct RegionState {
    hwnd: isize,
    width: i32,
    height: i32,
    radius: i32,
}

thread_local! {
    /// 各窗口最近一次设置的区域状态（按 hwnd 分别缓存，多浮窗不会互相顶掉）。
    static REGIONS: RefCell<Vec<RegionState>> = const { RefCell::new(Vec::new()) };
    /// 失败日志只记录一次，避免每帧刷屏。
    static FAILURE_LOGGED: Cell<bool> = const { Cell::new(false) };
}

/// 手动拖动本进程窗口（Win32 `GetCursorPos` + `SetWindowPos`）。
///
/// 不依赖 egui/winit 的 `ViewportCommand::StartDrag`：后者要求窗口已获得焦点，
/// 而且通过系统标题栏模态循环拖动在部分场景下会失败（例如悬浮球（不激活窗口）
/// 打开的班级抽取窗口，或 `StartDrag` 进入系统循环后状态未复位）。
/// 这里在 `drag_started` 时记录窗口左上角与光标屏幕坐标，每帧按光标位移
/// 直接移动窗口，不进入模态循环，也不需要焦点。
#[derive(Debug, Clone, Copy, Default)]
pub struct ManualDrag {
    /// 目标窗口句柄（`isize` 保存，0 表示未开始）。
    hwnd: isize,
    /// 开始拖动时窗口左上角（物理像素）。
    origin: (i32, i32),
    /// 开始拖动时光标屏幕坐标（物理像素）。
    start_cursor: (i32, i32),
    /// 上一次已应用的目标位置。
    last: (i32, i32),
    /// 是否正在拖动。
    moving: bool,
}

impl ManualDrag {
    /// 创建未激活的拖动状态。
    pub fn new() -> Self {
        Self::default()
    }

    /// 是否正在拖动。
    pub fn is_moving(&self) -> bool {
        self.moving
    }

    /// 开始拖动标题为 `title` 的本进程窗口；窗口/光标尚未就绪时返回 `false`。
    pub fn begin(&mut self, title: &str) -> bool {
        if self.moving {
            return true;
        }
        let Some(hwnd) = find_own_window(title) else {
            return false;
        };
        let mut rect = RECT::default();
        // SAFETY: `rect` 指向栈上的有效 RECT，仅查询窗口矩形。
        if unsafe { GetWindowRect(hwnd, std::ptr::addr_of_mut!(rect)) }.is_err() {
            return false;
        }
        let mut cursor = POINT::default();
        // SAFETY: `cursor` 指向栈上的有效 POINT，仅查询光标屏幕坐标。
        if unsafe { GetCursorPos(std::ptr::addr_of_mut!(cursor)) }.is_err() {
            return false;
        }
        self.hwnd = hwnd.0 as isize;
        self.origin = (rect.left, rect.top);
        self.start_cursor = (cursor.x, cursor.y);
        self.last = self.origin;
        self.moving = true;
        true
    }

    /// 按当前光标位置移动窗口；返回本帧是否实际调用了移动。
    pub fn update(&mut self) -> bool {
        if !self.moving || self.hwnd == 0 {
            return false;
        }
        let mut cursor = POINT::default();
        // SAFETY: `cursor` 指向栈上的有效 POINT，仅查询光标屏幕坐标。
        if unsafe { GetCursorPos(std::ptr::addr_of_mut!(cursor)) }.is_err() {
            return false;
        }
        let target = drag_target(self.origin, self.start_cursor, (cursor.x, cursor.y));
        if target == self.last {
            return false;
        }
        self.last = target;
        let hwnd = HWND(self.hwnd as *mut core::ffi::c_void);
        // SAFETY: hwnd 来自本进程窗口；不改变大小与 Z 序，不抢焦点。
        unsafe {
            SetWindowPos(
                hwnd,
                None,
                target.0,
                target.1,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
        }
        .is_ok()
    }

    /// 结束拖动并清空状态。
    pub fn end(&mut self) {
        *self = Self::default();
    }
}

/// 拖动目标窗口左上角 = 起始左上角 + 光标位移（物理像素）。
pub fn drag_target(origin: (i32, i32), start_cursor: (i32, i32), cursor: (i32, i32)) -> (i32, i32) {
    (
        origin
            .0
            .saturating_add(cursor.0.saturating_sub(start_cursor.0)),
        origin
            .1
            .saturating_add(cursor.1.saturating_sub(start_cursor.1)),
    )
}

/// 按标题查找属于当前进程的窗口；同名但属于其它进程的窗口不算。
fn find_own_window(title: &str) -> Option<HWND> {
    let title = HSTRING::from(title);
    // SAFETY: 仅按标题查询窗口，类名为空表示不限；标题在调用期间有效。
    let hwnd = unsafe { FindWindowW(PCWSTR::null(), &title) }.ok()?;
    let mut process = 0u32;
    // SAFETY: 输出参数指向栈上的有效 u32。
    unsafe { GetWindowThreadProcessId(hwnd, Some(std::ptr::addr_of_mut!(process))) };
    // SAFETY: 无参数、无副作用的查询。
    let current = unsafe { GetCurrentProcessId() };
    (process != 0 && process == current).then_some(hwnd)
}

/// 缓存命中：状态相同且窗口属性仍标记为同一半径（排除 HWND 被系统复用的情况）。
fn is_applied(hwnd: HWND, state: RegionState) -> bool {
    let cached = REGIONS.with(|regions| regions.borrow().contains(&state));
    if !cached {
        return false;
    }
    // SAFETY: 只读取本模块写入的整数窗口属性，不触碰指针。
    let marker = unsafe { GetPropW(hwnd, REGION_PROP) };
    marker.0 as usize == encode_marker(state.radius)
}

/// 记录已应用的区域状态并写入窗口属性标记。
fn mark_applied(hwnd: HWND, state: RegionState) {
    REGIONS.with(|regions| {
        let mut regions = regions.borrow_mut();
        match regions.iter_mut().find(|entry| entry.hwnd == state.hwnd) {
            Some(entry) => *entry = state,
            None => regions.push(state),
        }
    });
    set_marker(hwnd, state.radius);
}

/// 写入窗口属性标记（半径 0 编码为 1，未设置时为 0）。
fn set_marker(hwnd: HWND, radius: i32) {
    let value = encode_marker(radius) as *mut core::ffi::c_void;
    // SAFETY: 仅在本进程窗口上保存一个整数编码值，不持有任何指针。
    let _ = unsafe { SetPropW(hwnd, REGION_PROP, Some(HANDLE(value))) };
}

fn encode_marker(radius: i32) -> usize {
    radius.max(0) as usize + 1
}

/// 创建圆角矩形区域并交给窗口；失败时释放区域避免 GDI 泄漏。
fn apply_region(hwnd: HWND, right: i32, bottom: i32, ellipse_w: i32, ellipse_h: i32) -> bool {
    // SAFETY: 仅按参数创建 GDI 区域，不访问其它共享状态。
    let region = unsafe { CreateRoundRectRgn(0, 0, right, bottom, ellipse_w, ellipse_h) };
    if region.is_invalid() {
        return false;
    }
    // SAFETY: `hwnd` 已校验属于本进程；成功后区域所有权归系统，不再由调用方释放。
    let ok = unsafe { SetWindowRgn(hwnd, Some(region), true) } != 0;
    if !ok {
        // SAFETY: 设置失败时区域仍归调用方所有，必须删除以免泄漏。
        unsafe {
            let _ = DeleteObject(region.into());
        }
    }
    ok
}

/// 移除窗口区域（方角）；系统负责释放原有区域。
fn clear_region(hwnd: HWND) -> bool {
    // SAFETY: `hwnd` 已校验属于本进程；`None` 表示取消区域，系统重新绘制窗口。
    unsafe { SetWindowRgn(hwnd, None, true) != 0 }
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

    #[test]
    fn region_params_scales_with_dpi() {
        // 100% DPI：12 points → 12 物理像素
        assert_eq!(region_params(12.0, 1.0, 800, 600), Some((801, 601, 24, 24)));
        // 150% DPI：12 points → 18 物理像素
        assert_eq!(
            region_params(12.0, 1.5, 1200, 900),
            Some((1201, 901, 36, 36))
        );
        // 125% DPI：10 * 1.25 = 12.5 → 四舍五入 13 物理像素
        assert_eq!(
            region_params(10.0, 1.25, 400, 300),
            Some((401, 301, 26, 26))
        );
    }

    #[test]
    fn region_params_clamps_radius_to_half_short_side() {
        // 高度 80 → 半径上限 40（椭圆直径 80）
        assert_eq!(region_params(60.0, 1.0, 400, 80), Some((401, 81, 80, 80)));
        // 高 DPI 换算后超过上限同样夹紧
        assert_eq!(region_params(24.0, 3.0, 400, 80), Some((401, 81, 80, 80)));
    }

    #[test]
    fn region_params_returns_none_for_square_or_invalid() {
        assert_eq!(region_params(0.0, 1.0, 400, 80), None);
        assert_eq!(region_params(-1.0, 1.0, 400, 80), None);
        assert_eq!(region_params(0.5, 1.0, 400, 80), None);
        // 0.51 * 0.5 = 0.255 → 不足 1 物理像素，按方角处理
        assert_eq!(region_params(0.51, 0.5, 400, 80), None);
        // 无效尺寸与缩放比
        assert_eq!(region_params(12.0, 1.0, 0, 80), None);
        assert_eq!(region_params(12.0, 1.0, 400, 0), None);
        assert_eq!(region_params(12.0, 0.0, 400, 80), None);
    }

    #[test]
    fn drag_target_follows_cursor_delta() {
        // 光标向右下移动 (30, -20)：窗口左上角同向移动
        assert_eq!(drag_target((100, 200), (500, 400), (530, 380)), (130, 180));
        // 光标未动：窗口不动
        assert_eq!(drag_target((100, 200), (500, 400), (500, 400)), (100, 200));
        // 反向拖动与极端坐标不溢出
        assert_eq!(drag_target((0, 0), (10, 10), (-50, 40)), (-60, 30));
        assert_eq!(
            drag_target((i32::MAX, i32::MIN), (0, 0), (10, -10)),
            (i32::MAX, i32::MIN)
        );
    }

    #[test]
    fn manual_drag_starts_idle_and_resets_on_end() {
        let mut drag = ManualDrag::new();
        assert!(!drag.is_moving());
        // 未开始时更新是安全的空操作
        assert!(!drag.update());
        drag.end();
        assert!(!drag.is_moving());
    }
}
