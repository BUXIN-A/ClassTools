//! 悬浮球的原生 Win32 分层窗口实现：彻底绕开 egui/wgpu 的窗口透明合成。
//!
//! 关键点：
//! - 窗口样式 `WS_POPUP` + 扩展样式 `WS_EX_LAYERED | WS_EX_TOOLWINDOW |
//!   WS_EX_TOPMOST | WS_EX_NOACTIVATE`：无边框、不进任务栏、始终置顶、不抢焦点；
//! - 每次重绘在 CPU 生成 32 位 top-down DIB（BGRA、**预乘 alpha**），
//!   再交给 `UpdateLayeredWindow(ULW_ALPHA)` 合成；alpha=0 的像素由系统自动
//!   点击穿透，因此不需要额外 region；
//! - 位置与尺寸全部使用物理像素：配置里的逻辑坐标按 `ppp` 换算，
//!   工作区来自 `core::window::primary_work_area`（同样是物理像素）；
//! - 拖动**手动实现**：`WM_LBUTTONDOWN` 记录按下基准并 `SetCapture`，
//!   `WM_MOUSEMOVE` 用 `GetCursorPos` 取屏幕坐标后 `SetWindowPos` 移动，
//!   `WM_LBUTTONUP` 落定位置。刻意不使用 `WM_NCLBUTTONDOWN + HTCAPTION` 的
//!   系统模态拖动循环——那个循环会阻塞主线程消息泵，实测导致“未响应”；
//! - 窗口在 egui 主线程创建，winit 的消息循环负责把消息分发给 [`wnd_proc`]；
//!   回调只读写 [`BallState`]，不触碰 egui 与模块，模块每帧 [`NativeWindow::sync`]
//!   写入配置并取走 [`NativeWindow::drain`] 得到的事件；
//! - 动画（约 200ms ease-out）由 `SetTimer` 驱动，结束后立即 `KillTimer`。

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use egui::{Pos2, Rect, Vec2};
use windows::Win32::Foundation::{
    COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, HBRUSH,
    HDC, HGDIOBJ, ReleaseDC, SelectObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetCursorPos, GetWindowLongPtrW,
    GetWindowRect, HCURSOR, HWND_TOPMOST, IDC_HAND, KillTimer, LoadCursorW, MA_NOACTIVATE,
    RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER,
    SWP_NOSIZE, SetCursor, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, ULW_ALPHA,
    UnregisterClassW, UpdateLayeredWindow, WM_CAPTURECHANGED, WM_DESTROY, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCDESTROY, WM_SETCURSOR, WM_TIMER,
    WNDCLASS_STYLES, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};
use windows::core::{PCWSTR, w};

use super::ball::{
    BallEvent, Geometry, Hit, IconBitmap, RenderInput, canvas_side, clamp_ball_position, geometry,
    hit_test, load_icon, physical_to_points, render_frame, window_origin, work_area_points,
};
use super::config::BALL_SIZE_RANGE;
use crate::core::window::primary_work_area;

/// 窗口类名（仅本进程使用，避免与其他窗口类冲突）。
const CLASS_NAME: PCWSTR = w!("ClassToolsBallWindow");
/// 窗口标题（与类名区分，便于调试工具识别）。
const WINDOW_TITLE: PCWSTR = w!("ClassToolsBall");
/// 动画定时器 id。
const TIMER_ID: usize = 1;
/// 动画定时器间隔（毫秒，约 60fps）。
const TIMER_INTERVAL_MS: u32 = 16;
/// 展开/收起动画时长（秒）。
const ANIM_SECONDS: f32 = 0.2;
/// 判定为拖动的最小位移（像素）。
const DRAG_THRESHOLD: i32 = 4;

/// 窗口类是否已注册（类只注册一次）。
static CLASS_READY: AtomicBool = AtomicBool::new(false);
/// 当前存活的悬浮球窗口数量（归零时注销窗口类）。
static INSTANCES: AtomicUsize = AtomicUsize::new(0);

/// 展开/收起动画。
#[derive(Clone, Copy)]
struct Anim {
    /// 开始时刻。
    start: Instant,
    /// 起始进度。
    from: f32,
    /// 目标进度。
    to: f32,
}

/// 手动拖动的基准（全部为物理像素的屏幕坐标）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DragAnchor {
    /// 按下时的光标屏幕坐标。
    screen: (i32, i32),
    /// 按下时的窗口左上角。
    origin: (i32, i32),
}

/// 一次鼠标按下：客户点用于点击判定，拖动基准缺失时只支持点击。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Press {
    /// 按下点（客户区物理像素）。
    client: (i32, i32),
    /// 拖动基准（取不到系统光标或窗口矩形时为 `None`）。
    anchor: Option<DragAnchor>,
}

/// 悬浮球窗口的全部可变状态（模块线程与 WndProc 共享）。
struct BallState {
    // ---- 模块每帧写入的配置 ----
    /// 球体直径（逻辑像素）。
    size: f32,
    /// 缩放比例。
    ppp: f32,
    /// 不透明度。
    opacity: f32,
    /// 是否播放动画。
    animate: bool,
    /// 展开环中的工具。
    tools: Vec<super::ball::Tool>,
    /// 收起状态窗口左上角（逻辑像素）。
    collapsed: Pos2,
    /// 上一次从模块收到的收起位置（用于识别“模块改了位置”）。
    last_cfg_pos: Option<Pos2>,
    /// 是否应当显示。
    visible: bool,
    // ---- 交互与动画 ----
    /// 是否展开。
    expanded: bool,
    /// 展开进度（0–1）。
    progress: f32,
    /// 进行中的动画。
    anim: Option<Anim>,
    /// 当前悬停目标。
    hover: Hit,
    /// 按下状态（未按下为 `None`）。
    press: Option<Press>,
    /// 是否已超过阈值进入手动拖动。
    dragging: bool,
    /// 待模块取走的事件。
    events: VecDeque<BallEvent>,
    /// 定时器是否在运行。
    timer: bool,
    // ---- 窗口与位图 ----
    /// 窗口句柄（`isize` 保存，保证状态可跨线程传递）。
    hwnd: isize,
    /// 内存 DC。
    mem_dc: isize,
    /// DIB 位图。
    dib: isize,
    /// DIB 原来的位图（SelectObject 返回值，销毁前需还原）。
    old_bitmap: isize,
    /// DIB 像素首地址。
    bits: usize,
    /// 当前 DIB 边长（0 表示尚未创建）。
    surface: u32,
    /// 球体图标缓存（按直径缩放）。
    icon: Option<IconBitmap>,
    /// 图标解码是否已失败（失败后不再重试）。
    icon_failed: bool,
    /// 窗口当前是否已显示。
    shown: bool,
}

impl Default for BallState {
    fn default() -> Self {
        Self {
            size: 64.0,
            ppp: 1.0,
            opacity: 0.9,
            animate: true,
            tools: Vec::new(),
            collapsed: Pos2::ZERO,
            last_cfg_pos: None,
            visible: false,
            expanded: false,
            progress: 0.0,
            anim: None,
            hover: Hit::None,
            press: None,
            dragging: false,
            events: VecDeque::new(),
            timer: false,
            hwnd: 0,
            mem_dc: 0,
            dib: 0,
            old_bitmap: 0,
            bits: 0,
            surface: 0,
            icon: None,
            icon_failed: false,
            shown: false,
        }
    }
}

/// 模块每帧同步给窗口的配置。
pub struct BallFrameSpec<'a> {
    /// 球体直径（逻辑像素）。
    pub size: f32,
    /// 缩放比例。
    pub ppp: f32,
    /// 不透明度。
    pub opacity: f32,
    /// 是否播放动画。
    pub animate: bool,
    /// 展开环中的工具。
    pub tools: &'a [super::ball::Tool],
    /// 收起状态窗口左上角（逻辑像素）。
    pub collapsed: Pos2,
    /// 是否显示。
    pub visible: bool,
}

impl BallState {
    /// 当前几何尺寸。
    fn geometry(&self) -> Geometry {
        geometry(self.size)
    }

    /// 窗口句柄。
    fn hwnd(&self) -> Option<HWND> {
        if self.hwnd == 0 {
            None
        } else {
            Some(HWND(self.hwnd as *mut core::ffi::c_void))
        }
    }

    /// 切换展开状态；`animated` 为假时立即跳到目标进度。
    fn set_expanded(&mut self, expanded: bool, animated: bool) {
        if self.expanded == expanded {
            return;
        }
        let from = self.progress;
        self.expanded = expanded;
        let to = if expanded { 1.0 } else { 0.0 };
        if animated {
            self.anim = Some(Anim {
                start: Instant::now(),
                from,
                to,
            });
            self.start_timer();
        } else {
            self.progress = to;
            self.anim = None;
            self.stop_timer();
        }
    }

    /// 推进动画（由 `WM_TIMER` 驱动）。
    fn advance(&mut self) {
        let Some(anim) = self.anim else {
            self.stop_timer();
            return;
        };
        let ratio = anim.start.elapsed().as_secs_f32() / ANIM_SECONDS;
        if ratio >= 1.0 {
            self.progress = anim.to;
            self.anim = None;
            self.stop_timer();
        } else {
            self.progress = anim.from + (anim.to - anim.from) * ease_out(ratio);
        }
    }

    /// 启动 16ms 定时器（仅在动画期间运行）。
    fn start_timer(&mut self) {
        if self.timer {
            return;
        }
        let Some(hwnd) = self.hwnd() else {
            return;
        };
        // SAFETY: hwnd 为本窗口且在本线程创建；无回调函数（None）时系统投递 WM_TIMER。
        let id = unsafe { SetTimer(Some(hwnd), TIMER_ID, TIMER_INTERVAL_MS, None) };
        self.timer = id != 0;
    }

    /// 结束定时器。
    fn stop_timer(&mut self) {
        if !self.timer {
            return;
        }
        if let Some(hwnd) = self.hwnd() {
            // SAFETY: 仅停止本窗口的定时器，失败不影响窗口状态。
            let _ = unsafe { KillTimer(Some(hwnd), TIMER_ID) };
        }
        self.timer = false;
    }

    /// 命中测试（客户区物理像素）。
    fn hit_at(&self, x: f32, y: f32) -> Hit {
        hit_test(
            self.geometry(),
            self.ppp,
            self.progress,
            &self.tools,
            (x, y),
        )
    }

    /// 由拖动结束时的窗口矩形反推收起状态左上角（逻辑像素，已夹回工作区）。
    fn collapsed_from_rect(&self, rect: RECT) -> Pos2 {
        self.collapsed_from_rect_in(rect, work_area_points(self.ppp))
    }

    /// [`collapsed_from_rect`] 的可测试版本：工作区由调用方给定（逻辑像素）。
    fn collapsed_from_rect_in(&self, rect: RECT, work: Rect) -> Pos2 {
        let geometry = self.geometry();
        let side = canvas_side(geometry, self.ppp, self.progress) as f32;
        let center = physical_to_points(
            rect.left as f32 + side * 0.5,
            rect.top as f32 + side * 0.5,
            self.ppp,
        );
        let top_left = center - Vec2::splat(geometry.ball * 0.5);
        clamp_ball_position(top_left, Vec2::splat(geometry.ball), work)
    }

    /// 结束手动拖动：读取窗口最终矩形，反算收起位置并通知模块。
    fn finish_drag(&mut self, hwnd: HWND) {
        self.dragging = false;
        self.press = None;
        self.hover = Hit::None;
        let mut rect = RECT::default();
        // SAFETY: rect 指向栈上有效 RECT，hwnd 为本窗口。
        if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
            self.present();
            return;
        }
        let moved = self.collapsed_from_rect(rect);
        self.collapsed = moved;
        self.events.push_back(BallEvent::Moved(moved));
        self.present();
    }

    /// 显示窗口并保持置顶（已显示时不做任何事）。
    fn show(&mut self) {
        if self.shown {
            return;
        }
        let Some(hwnd) = self.hwnd() else {
            return;
        };
        // SAFETY: hwnd 有效；SW_SHOWNOACTIVATE 不抢焦点，置顶只调整 z 序。
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
        self.shown = true;
    }

    /// 隐藏窗口并立即收起（黑板打开或模块停用时调用）。
    fn hide(&mut self) {
        self.set_expanded(false, false);
        self.press = None;
        self.dragging = false;
        self.hover = Hit::None;
        self.events.clear();
        if !self.shown {
            return;
        }
        if let Some(hwnd) = self.hwnd() {
            // SAFETY: hwnd 有效，仅切换可见性。
            let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
        }
        self.shown = false;
    }

    /// 重建 DIB 与内存 DC（边长变化时调用）。
    fn ensure_surface(&mut self, side: u32) -> bool {
        if self.surface == side && self.bits != 0 {
            return true;
        }
        self.release_surface();
        // SAFETY: 全部为 GDI 资源创建，句柄在释放前一直有效；失败路径已逐个回收。
        unsafe {
            let screen = GetDC(None);
            if screen.0.is_null() {
                log::warn!("悬浮球无法获取屏幕 DC");
                return false;
            }
            let mem = CreateCompatibleDC(Some(screen));
            let mut info = BITMAPINFO::default();
            info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = side as i32;
            // 负高度表示 top-down DIB：首行即屏幕第一行
            info.bmiHeader.biHeight = -(side as i32);
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            info.bmiHeader.biCompression = BI_RGB.0;
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let created = CreateDIBSection(Some(mem), &info, DIB_RGB_COLORS, &mut bits, None, 0);
            let dib = match created {
                Ok(dib) if !dib.0.is_null() && !bits.is_null() => dib,
                other => {
                    if let Err(err) = other {
                        log::warn!("悬浮球位图创建失败：{err}");
                    }
                    let _ = DeleteDC(mem);
                    ReleaseDC(None, screen);
                    return false;
                }
            };
            let previous = SelectObject(mem, HGDIOBJ::from(dib));
            ReleaseDC(None, screen);
            self.mem_dc = mem.0 as isize;
            self.dib = dib.0 as isize;
            self.old_bitmap = previous.0 as isize;
            self.bits = bits as usize;
            self.surface = side;
        }
        true
    }

    /// 释放 DIB 与内存 DC。
    fn release_surface(&mut self) {
        // SAFETY: 句柄均来自 ensure_surface，且只释放一次（释放后字段清零）。
        unsafe {
            if self.mem_dc != 0 {
                let mem = HDC(self.mem_dc as *mut core::ffi::c_void);
                if self.old_bitmap != 0 {
                    SelectObject(mem, HGDIOBJ(self.old_bitmap as *mut core::ffi::c_void));
                }
                if self.dib != 0 {
                    let _ = DeleteObject(HGDIOBJ(self.dib as *mut core::ffi::c_void));
                }
                let _ = DeleteDC(mem);
            }
        }
        self.mem_dc = 0;
        self.dib = 0;
        self.old_bitmap = 0;
        self.bits = 0;
        self.surface = 0;
    }

    /// 渲染并呈现一帧。
    fn present(&mut self) {
        let Some(hwnd) = self.hwnd() else {
            return;
        };
        let geometry = self.geometry();
        let side = canvas_side(geometry, self.ppp, self.progress);
        let ball_px = (geometry.ball * self.ppp).round().max(1.0) as u32;
        if !self.icon_failed && self.icon.as_ref().map(|icon| icon.side) != Some(ball_px) {
            match load_icon(ball_px) {
                Some(icon) => self.icon = Some(icon),
                None => {
                    self.icon_failed = true;
                    log::warn!("悬浮球图标不可用，改用强调色圆兜底");
                }
            }
        }
        if !self.ensure_surface(side) {
            return;
        }

        let frame = render_frame(&RenderInput {
            geometry,
            ppp: self.ppp,
            progress: self.progress,
            opacity: self.opacity,
            tools: &self.tools,
            hover: self.hover,
            icon: self.icon.as_ref(),
        });
        if frame.side != side {
            log::warn!(
                "悬浮球位图尺寸不一致（渲染 {}，窗口 {}），本帧跳过呈现",
                frame.side,
                side
            );
            return;
        }
        // SAFETY: bits 指向 side×side×4 字节的 DIB 像素区，frame 尺寸与其一致。
        unsafe {
            let target = std::slice::from_raw_parts_mut(self.bits as *mut u8, frame.pixels.len());
            target.copy_from_slice(&frame.pixels);
        }

        let (x, y) = window_origin(geometry, self.ppp, self.progress, self.collapsed);
        // SAFETY: hwnd 与 mem_dc 有效；UpdateLayeredWindow 立即取走位图内容。
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                side as i32,
                side as i32,
                SWP_NOACTIVATE,
            );
            let destination = POINT { x, y };
            let size = SIZE {
                cx: side as i32,
                cy: side as i32,
            };
            let source = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                // 位图使用预乘 alpha，必须声明 AC_SRC_ALPHA
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            if let Err(err) = UpdateLayeredWindow(
                hwnd,
                None,
                Some(&destination),
                Some(&size),
                Some(HDC(self.mem_dc as *mut core::ffi::c_void)),
                Some(&source),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            ) {
                log::warn!("悬浮球呈现失败：{err}");
            }
        }
    }
}

/// ease-out 曲线（三次）。
fn ease_out(ratio: f32) -> f32 {
    1.0 - (1.0 - ratio).powi(3)
}

/// 客户区坐标（`WM_MOUSEMOVE` / `WM_LBUTTONDOWN` 的 LPARAM）。
fn client_point(lparam: LPARAM) -> (i32, i32) {
    let value = lparam.0 as i32;
    let x = (value & 0xFFFF) as i16 as i32;
    let y = ((value >> 16) & 0xFFFF) as i16 as i32;
    (x, y)
}

/// 当前光标的屏幕坐标（物理像素）；失败时返回 `None`。
fn cursor_pos() -> Option<(i32, i32)> {
    let mut point = POINT::default();
    // SAFETY: point 指向栈上有效 POINT，系统只写入光标坐标。
    unsafe { GetCursorPos(&mut point) }.ok()?;
    Some((point.x, point.y))
}

/// 光标相对按下点的位移是否已超过拖动阈值（任一方向）。
fn exceeds_drag_threshold(press_screen: (i32, i32), cursor_screen: (i32, i32)) -> bool {
    (cursor_screen.0 - press_screen.0)
        .abs()
        .max((cursor_screen.1 - press_screen.1).abs())
        > DRAG_THRESHOLD
}

/// 拖动位移：按下时的窗口左上角 + 光标屏幕位移。
fn drag_origin(
    origin: (i32, i32),
    press_screen: (i32, i32),
    cursor_screen: (i32, i32),
) -> (i32, i32) {
    (
        origin.0 + (cursor_screen.0 - press_screen.0),
        origin.1 + (cursor_screen.1 - press_screen.1),
    )
}

/// 把窗口左上角夹回工作区（物理像素；窗口大于工作区时贴左上角）。
fn clamp_window_origin(origin: (i32, i32), side: i32, work: Rect) -> (i32, i32) {
    if work.width() <= 0.0 || work.height() <= 0.0 {
        return origin;
    }
    let side = side.max(1);
    let left = work.left() as i32;
    let top = work.top() as i32;
    let max_x = (work.right() as i32 - side).max(left);
    let max_y = (work.bottom() as i32 - side).max(top);
    (origin.0.clamp(left, max_x), origin.1.clamp(top, max_y))
}

/// 拖动一步的目标窗口左上角：位移后夹回工作区。
fn drag_window_origin(
    anchor: DragAnchor,
    cursor_screen: (i32, i32),
    side: i32,
    work: Rect,
) -> (i32, i32) {
    clamp_window_origin(
        drag_origin(anchor.origin, anchor.screen, cursor_screen),
        side,
        work,
    )
}

/// 手型光标（缓存在进程内，只加载一次）。
fn hand_cursor() -> HCURSOR {
    static HAND: OnceLock<isize> = OnceLock::new();
    let raw = *HAND.get_or_init(|| {
        // SAFETY: 系统光标资源不需要释放，失败时退回默认箭头。
        unsafe {
            LoadCursorW(None, IDC_HAND)
                .map(|cursor| cursor.0 as isize)
                .unwrap_or(0)
        }
    });
    HCURSOR(raw as *mut core::ffi::c_void)
}

/// 注册窗口类（进程内只注册一次）。
fn ensure_class(instance: HINSTANCE) -> bool {
    if CLASS_READY.load(Ordering::SeqCst) {
        return true;
    }
    let class = WNDCLASSW {
        style: WNDCLASS_STYLES(0),
        lpfnWndProc: Some(wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: instance,
        // 图标由我们自己绘制，窗口本身不显示标题栏与图标
        hIcon: Default::default(),
        hCursor: hand_cursor(),
        hbrBackground: HBRUSH::default(),
        lpszMenuName: PCWSTR::null(),
        lpszClassName: CLASS_NAME,
    };
    // SAFETY: class 指向栈上的完整 WNDCLASSW，字段均有效。
    let atom = unsafe { RegisterClassW(&class) };
    if atom == 0 {
        log::warn!("悬浮球窗口类注册失败（可能已存在同名类）");
    }
    CLASS_READY.store(true, Ordering::SeqCst);
    true
}

/// 原生分层窗口句柄与共享状态。
pub struct NativeWindow {
    /// 窗口句柄。
    hwnd: HWND,
    /// 与 WndProc 共享的状态。
    shared: Arc<Mutex<BallState>>,
}

impl NativeWindow {
    /// 创建隐藏的悬浮球窗口；失败时返回 `None`（调用方只记录日志，不崩溃）。
    pub fn create() -> Option<Self> {
        // SAFETY: 取当前模块实例，用于注册窗口类。
        let instance = match unsafe { GetModuleHandleW(None) } {
            Ok(module) => HINSTANCE(module.0),
            Err(err) => {
                log::warn!("悬浮球无法获取模块句柄：{err}");
                return None;
            }
        };
        if !ensure_class(instance) {
            return None;
        }

        // SAFETY: 样式与参数均合法，窗口创建在 egui 主线程（与 winit 消息循环同线程）。
        let created = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                CLASS_NAME,
                WINDOW_TITLE,
                WS_POPUP,
                0,
                0,
                64,
                64,
                None,
                None,
                Some(instance),
                None,
            )
        };
        let hwnd = match created {
            Ok(hwnd) if !hwnd.0.is_null() => hwnd,
            Ok(_) => {
                log::warn!("悬浮球窗口句柄为空");
                return None;
            }
            Err(err) => {
                log::warn!("悬浮球窗口创建失败：{err}");
                return None;
            }
        };

        let shared = Arc::new(Mutex::new(BallState::default()));
        if let Ok(mut state) = shared.lock() {
            state.hwnd = hwnd.0 as isize;
        }
        // 共享状态挂在 GWLP_USERDATA 上，WndProc 通过它读写交互状态
        let raw = Box::into_raw(Box::new(shared.clone()));
        // SAFETY: raw 指向堆上的 Arc，窗口销毁时（WM_NCDESTROY）取回并释放。
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize);
        }
        INSTANCES.fetch_add(1, Ordering::SeqCst);
        log::info!("悬浮球分层窗口已创建");
        Some(Self { hwnd, shared })
    }

    /// 同步配置、显示/隐藏并重绘。
    pub fn sync(&self, spec: &BallFrameSpec<'_>) {
        let Ok(mut state) = self.shared.lock() else {
            return;
        };
        state.size = spec.size.clamp(BALL_SIZE_RANGE.0, BALL_SIZE_RANGE.1);
        state.ppp = spec.ppp.max(0.05);
        state.opacity = spec.opacity;
        state.animate = spec.animate;
        state.tools.clear();
        state.tools.extend_from_slice(spec.tools);
        state.visible = spec.visible;
        // 模块只有在“位置真的变了”时才覆盖窗口位置：
        // 拖动结束后模块保存前仍会送来旧坐标，直接采用会让球回跳。
        if state.last_cfg_pos != Some(spec.collapsed) {
            state.last_cfg_pos = Some(spec.collapsed);
            state.collapsed = spec.collapsed;
        }

        if !state.visible {
            state.hide();
            return;
        }
        if state.dragging || state.press.is_some() {
            // 按下 / 手动拖动期间不抢位置，避免与 WndProc 里的移动冲突
            state.show();
            return;
        }
        // 先渲染再显示：避免窗口首次出现时在默认位置闪一下
        state.present();
        state.show();
    }

    /// 隐藏悬浮球（黑板打开或模块停用）。
    pub fn hide(&self) {
        if let Ok(mut state) = self.shared.lock() {
            state.visible = false;
            state.hide();
        }
    }

    /// 收起悬浮球（打开工具后调用）。
    pub fn collapse(&self, animated: bool) {
        if let Ok(mut state) = self.shared.lock() {
            state.set_expanded(false, animated);
            if !state.dragging {
                state.present();
            }
        }
    }

    /// 取走全部待处理事件。
    pub fn drain(&self) -> Vec<BallEvent> {
        match self.shared.lock() {
            Ok(mut state) => state.events.drain(..).collect(),
            Err(_) => Vec::new(),
        }
    }
}

impl Drop for NativeWindow {
    fn drop(&mut self) {
        // SAFETY: hwnd 由本结构独占，销毁后不再使用。
        let _ = unsafe { DestroyWindow(self.hwnd) };
        if let Ok(mut state) = self.shared.lock() {
            state.stop_timer();
            state.release_surface();
            state.hwnd = 0;
        }
        if INSTANCES.fetch_sub(1, Ordering::SeqCst) <= 1 {
            // 最后一个窗口销毁后注销窗口类，下次启用时重新注册
            if let Ok(module) = unsafe { GetModuleHandleW(None) } {
                // SAFETY: 类名由本模块注册，此时已无窗口使用它。
                let _ = unsafe { UnregisterClassW(CLASS_NAME, Some(HINSTANCE(module.0))) };
            }
            CLASS_READY.store(false, Ordering::SeqCst);
        }
        log::info!("悬浮球分层窗口已销毁");
    }
}

/// 读取挂在窗口上的共享状态。
///
/// # Safety
/// 调用方必须保证 `hwnd` 由 [`NativeWindow::create`] 创建且尚未销毁。
unsafe fn shared_state(hwnd: HWND) -> Option<Arc<Mutex<BallState>>> {
    // SAFETY: 仅读取本模块写入的 GWLP_USERDATA。
    let raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
    if raw == 0 {
        return None;
    }
    // SAFETY: raw 为 Box<Arc<Mutex<BallState>>> 的指针，生命周期覆盖到窗口销毁。
    let arc = unsafe { &*(raw as *const Arc<Mutex<BallState>>) };
    Some(arc.clone())
}

/// 悬浮球窗口的消息处理。
unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCDESTROY {
        // 取回并释放挂在窗口上的共享状态
        let raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
        if raw != 0 {
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(raw as *mut Arc<Mutex<BallState>>));
            }
        }
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    let Some(shared) = (unsafe { shared_state(hwnd) }) else {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    };
    // SetWindowPos / ShowWindow 可能在处理消息的过程中同步派发新消息（重入），
    // 此时直接交给默认处理，避免同一把锁被重复加锁而死锁。
    let Ok(mut state) = shared.try_lock() else {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    };

    let result = handle_message(&mut state, hwnd, msg, wparam, lparam);
    drop(state);
    result
}

/// 单条消息的具体处理（返回 `LRESULT`）。
///
/// 拖动完全在本函数内完成：不使用 `HTCAPTION` 的系统模态拖动循环，
/// 主线程消息泵始终可继续处理消息。
fn handle_message(
    state: &mut BallState,
    hwnd: HWND,
    msg: u32,
    _wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        // 不抢焦点：点击悬浮球不激活窗口，也不影响当前前台程序
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_SETCURSOR => {
            // SAFETY: 设置系统光标，不涉及本窗口状态。
            unsafe { SetCursor(Some(hand_cursor())) };
            LRESULT(1)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = client_point(lparam);
            let mut rect = RECT::default();
            // SAFETY: rect 指向栈上有效 RECT，hwnd 为本窗口。
            let origin = match unsafe { GetWindowRect(hwnd, &mut rect) } {
                Ok(()) => Some((rect.left, rect.top)),
                Err(_) => None,
            };
            // 按下只记录基准，不立刻移动窗口
            state.press = Some(Press {
                client: (x, y),
                anchor: cursor_pos()
                    .zip(origin)
                    .map(|(screen, origin)| DragAnchor { screen, origin }),
            });
            state.dragging = false;
            // SAFETY: 捕获鼠标，保证移出窗口后仍能收到 WM_MOUSEMOVE / WM_LBUTTONUP。
            unsafe { SetCapture(hwnd) };
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let Some(press) = state.press else {
                // 未按下：只更新悬停高亮
                let (x, y) = client_point(lparam);
                let hit = state.hit_at(x as f32, y as f32);
                if hit != state.hover {
                    state.hover = hit;
                    state.present();
                }
                return LRESULT(0);
            };
            let Some(anchor) = press.anchor else {
                return LRESULT(0);
            };
            let Some(cursor) = cursor_pos() else {
                return LRESULT(0);
            };
            // 位移不足阈值时仍按点击处理，窗口不动
            if !state.dragging && !exceeds_drag_threshold(anchor.screen, cursor) {
                return LRESULT(0);
            }
            if !state.dragging {
                state.dragging = true;
                state.hover = Hit::None;
            }
            let side = canvas_side(state.geometry(), state.ppp, state.progress) as i32;
            let (x, y) = drag_window_origin(anchor, cursor, side, primary_work_area());
            // SAFETY: 只移动本窗口；尺寸、z 序与激活状态由 SWP 标志保持不变。
            let _ = unsafe {
                SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    x,
                    y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                )
            };
            // 拖动期间不调用 present：UpdateLayeredWindow 会按状态里的位置重置窗口
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let press = state.press.take();
            let dragging = std::mem::take(&mut state.dragging);
            // SAFETY: 释放本窗口捕获的鼠标。
            let _ = unsafe { ReleaseCapture() };
            if dragging {
                // 拖动结束：读取窗口真实矩形，换算回逻辑坐标并通知模块保存
                state.finish_drag(hwnd);
            } else if let Some(press) = press {
                // 未发生拖动：按按下位置判定点击目标（球切换展开 / 打开工具）
                let (x, y) = press.client;
                let animate = state.animate;
                match state.hit_at(x as f32, y as f32) {
                    Hit::Tool(index) => {
                        if let Some(tool) = state.tools.get(index).copied() {
                            state.events.push_back(BallEvent::Open(tool));
                        }
                        state.set_expanded(false, animate);
                    }
                    Hit::Ball => {
                        let target = !state.expanded;
                        state.set_expanded(target, animate);
                    }
                    Hit::None => {}
                }
                state.present();
            }
            LRESULT(0)
        }
        WM_TIMER => {
            state.advance();
            // 拖动期间不要抢位置，否则会按状态里的旧位置把窗口拉回去
            if !state.dragging {
                state.present();
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            // 捕获被系统或其它窗口拿走（例如切换到别的程序）时复位按下状态，
            // 避免收不到 WM_LBUTTONUP 导致悬浮球停止刷新
            let dragging = std::mem::take(&mut state.dragging);
            state.press = None;
            if dragging {
                // 拖动中丢失捕获：按结束拖动处理，落定位置并重绘
                state.finish_drag(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            state.stop_timer();
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, _wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::class_tools::ball::Tool;
    use egui::pos2;

    /// 测试用工作区（物理像素）。
    fn work() -> Rect {
        Rect::from_min_max(pos2(0.0, 0.0), pos2(1920.0, 1080.0))
    }

    /// 测试用窗口矩形（边长 64）。
    fn rect_at(x: i32, y: i32, side: i32) -> RECT {
        RECT {
            left: x,
            top: y,
            right: x + side,
            bottom: y + side,
        }
    }

    #[test]
    fn client_point_decodes_signed_coordinates() {
        let packed = ((50i32 & 0xFFFF) | ((-20i32 & 0xFFFF) << 16)) as isize;
        assert_eq!(client_point(LPARAM(packed)), (50, -20));
        assert_eq!(client_point(LPARAM(0)), (0, 0));
    }

    #[test]
    fn drag_origin_follows_cursor_offset() {
        // 光标右下位移 (+30, +30) → 窗口同样平移
        assert_eq!(drag_origin((100, 200), (50, 60), (80, 90)), (130, 230));
        // 光标左上位移 (-40, -50)
        assert_eq!(drag_origin((100, 200), (50, 60), (10, 10)), (60, 150));
        // 光标未动 → 窗口不动
        assert_eq!(drag_origin((100, 200), (50, 60), (50, 60)), (100, 200));
        // 多屏下可以有负坐标
        assert_eq!(drag_origin((-300, 40), (0, 0), (-10, -20)), (-310, 20));
    }

    #[test]
    fn clamp_window_origin_keeps_window_in_work_area() {
        assert_eq!(clamp_window_origin((-40, -30), 64, work()), (0, 0));
        assert_eq!(
            clamp_window_origin((5000, 5000), 64, work()),
            (1920 - 64, 1080 - 64)
        );
        assert_eq!(clamp_window_origin((100, 200), 64, work()), (100, 200));
        // 窗口比工作区还大时贴左上角，不出现负坐标
        assert_eq!(clamp_window_origin((50, 50), 4000, work()), (0, 0));
        // 工作区非法（零尺寸）时原样返回，避免把窗口拽到 (0, 0)
        assert_eq!(
            clamp_window_origin((123, 456), 64, Rect::from_min_size(Pos2::ZERO, Vec2::ZERO)),
            (123, 456)
        );
    }

    #[test]
    fn drag_window_origin_combines_offset_and_clamp() {
        let anchor = DragAnchor {
            screen: (500, 400),
            origin: (480, 380),
        };
        // 位移 (+20, +30) → 窗口左上角 (500, 410)
        assert_eq!(
            drag_window_origin(anchor, (520, 430), 64, work()),
            (500, 410)
        );
        // 拖出右下边界时夹回工作区内
        assert_eq!(
            drag_window_origin(anchor, (5000, 5000), 64, work()),
            (1920 - 64, 1080 - 64)
        );
        // 拖出左上边界时夹回原点
        assert_eq!(
            drag_window_origin(anchor, (-5000, -5000), 64, work()),
            (0, 0)
        );
    }

    #[test]
    fn small_movement_counts_as_click_not_drag() {
        let press = (500, 400);
        // 阈值内（含正好 4px）都算点击，窗口不移动
        for cursor in [(500, 400), (504, 400), (500, 404), (496, 396), (498, 402)] {
            assert!(
                !exceeds_drag_threshold(press, cursor),
                "位移 {cursor:?} 应仍按点击处理"
            );
        }
        // 任一方向超过 4px 即进入拖动
        assert!(exceeds_drag_threshold(press, (505, 400)));
        assert!(exceeds_drag_threshold(press, (500, 395)));
        assert!(exceeds_drag_threshold(press, (-100, 400)));
    }

    #[test]
    fn drop_without_drag_keeps_position() {
        // 未发生拖动时窗口矩形就是按下时的位置，反算结果与原来一致
        let mut state = BallState {
            size: 64.0,
            ppp: 1.0,
            collapsed: pos2(100.0, 200.0),
            ..BallState::default()
        };
        let (x, y) = window_origin(state.geometry(), state.ppp, state.progress, state.collapsed);
        let rect = rect_at(x, y, 64);
        assert_eq!(state.collapsed_from_rect_in(rect, work()), state.collapsed);

        // 拖动后落下：位置跟随矩形
        state.collapsed = state.collapsed_from_rect_in(rect_at(600, 300, 64), work());
        assert_eq!(state.collapsed, pos2(600.0, 300.0));
    }

    #[test]
    fn drop_clamps_out_of_range_position() {
        let state = BallState {
            size: 64.0,
            ppp: 1.0,
            ..BallState::default()
        };
        // 左上越界
        assert_eq!(
            state.collapsed_from_rect_in(rect_at(-80, -60, 64), work()),
            pos2(0.0, 0.0)
        );
        // 右下越界
        assert_eq!(
            state.collapsed_from_rect_in(rect_at(5000, 5000, 64), work()),
            pos2(1920.0 - 64.0, 1080.0 - 64.0)
        );
    }

    #[test]
    fn finish_drag_clears_state_and_reports_position() {
        // 没有真实窗口句柄时只复位交互状态，不会 panic
        let mut state = BallState {
            press: Some(Press {
                client: (10, 10),
                anchor: Some(DragAnchor {
                    screen: (500, 400),
                    origin: (480, 380),
                }),
            }),
            dragging: true,
            hover: Hit::Ball,
            ..BallState::default()
        };
        state.finish_drag(HWND::default());
        assert!(state.press.is_none());
        assert!(!state.dragging);
        assert_eq!(state.hover, Hit::None);
    }

    #[test]
    fn ease_out_is_monotonic_and_bounded() {
        assert_eq!(ease_out(0.0), 0.0);
        assert_eq!(ease_out(1.0), 1.0);
        assert!(ease_out(0.5) > 0.5);
        assert!(ease_out(0.6) > ease_out(0.5));
    }

    #[test]
    fn collapse_without_animation_snaps_progress() {
        let mut state = BallState {
            size: 96.0,
            ppp: 1.0,
            ..BallState::default()
        };
        // 动画关闭时立即跳到目标进度
        state.set_expanded(true, false);
        assert!(state.expanded);
        assert_eq!(state.progress, 1.0);
        assert!(state.anim.is_none());
        state.set_expanded(false, false);
        assert!(!state.expanded);
        assert_eq!(state.progress, 0.0);
        // 已是目标状态时不产生动画
        state.set_expanded(false, true);
        assert!(state.anim.is_none());
    }

    #[test]
    fn hide_resets_interaction_state() {
        let mut state = BallState {
            visible: true,
            press: Some(Press {
                client: (10, 10),
                anchor: Some(DragAnchor {
                    screen: (10, 10),
                    origin: (0, 0),
                }),
            }),
            dragging: true,
            expanded: true,
            progress: 1.0,
            ..BallState::default()
        };
        state.events.push_back(BallEvent::Open(Tool::Picker));

        state.hide();
        assert!(!state.expanded);
        assert_eq!(state.progress, 0.0);
        assert!(state.press.is_none());
        assert!(!state.dragging);
        assert!(state.events.is_empty());
    }
}
