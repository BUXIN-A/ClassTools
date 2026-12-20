//! 触屏掌拒：拦截 `WM_POINTER*`，把接触面积大的触点当作橡皮。
//!
//! 实现要点（仅 Windows）：
//! 1. 黑板视口创建后按标题定位窗口，用 `SetWindowSubclass` 在 winit 的
//!    WndProc 之前拦截 `WM_POINTERDOWN / WM_POINTERUPDATE / WM_POINTERUP /
//!    WM_POINTERCAPTURECHANGED`；
//! 2. `GetPointerInfo` 判断是否为触摸指针，`GetPointerTouchInfo` 取 `rcContact`
//!    计算接触面积（物理像素平方），面积达到阈值即视为手掌；
//! 3. 手掌触点整条消息（含后续 UPDATE / UP）不交给 `DefSubclassProc`，
//!    避免系统再把它合成为鼠标消息而产生笔迹；
//! 4. 子类化回调运行在 winit 线程，只做坐标采集：把客户区物理坐标写入
//!    全局线程安全缓冲，由界面每帧 [`drain`] 后作为橡皮轨迹应用。
//!
//! 任何一步失败都只记录日志并禁用掌拒，不影响黑板其余功能；
//! 关闭黑板时解除子类化。

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

use egui::{Pos2, Vec2, pos2};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Input::Pointer::{
    GetPointerInfo, GetPointerTouchInfo, POINTER_INFO, POINTER_TOUCH_INFO,
};
use windows::Win32::UI::Input::Touch::{REGISTER_TOUCH_WINDOW_FLAGS, RegisterTouchWindow};
use windows::Win32::UI::Shell::{
    DefSubclassProc, RemoveWindowSubclass, SUBCLASSPROC, SetWindowSubclass,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetWindowThreadProcessId, PT_TOUCH, WM_POINTERCAPTURECHANGED, WM_POINTERDOWN,
    WM_POINTERUP, WM_POINTERUPDATE,
};

/// 黑板窗口标题（与视口标题一致，用于定位 HWND）。
const WINDOW_TITLE: &str = "黑板";
/// 子类化 id（"CTBB"，仅需在本进程内唯一）。
const SUBCLASS_ID: usize = 0x4354_4242;
/// 定位窗口的最大尝试帧数。
const MAX_ATTEMPTS: u32 = 180;
/// 默认面积阈值（与配置默认值一致，仅用于日志与兜底）。
const DEFAULT_THRESHOLD: f32 = 400.0;

/// 掌拒是否启用（由界面按配置每帧写入）。
static ENABLED: AtomicBool = AtomicBool::new(false);
/// 面积阈值（以 `f32::to_bits` 存放）。
static THRESHOLD: AtomicU32 = AtomicU32::new(DEFAULT_THRESHOLD.to_bits());

/// 触点阶段。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PalmPhase {
    /// 按下。
    Down,
    /// 移动。
    Update,
    /// 抬起（或捕获丢失）。
    Up,
}

/// 手掌触点采样（客户区物理像素）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PalmSample {
    /// 客户区水平坐标（物理像素）。
    pub x: i32,
    /// 客户区垂直坐标（物理像素）。
    pub y: i32,
    /// 阶段。
    pub phase: PalmPhase,
}

impl PalmSample {
    /// 换算为画板坐标：物理像素 → 逻辑像素（points），再扣除当前页视图平移。
    pub fn canvas_point(self, ppp: f32, pan: Vec2) -> Pos2 {
        let ppp = if ppp > 0.0 { ppp } else { 1.0 };
        pos2(self.x as f32 / ppp, self.y as f32 / ppp) - pan
    }
}

/// 是否按手掌处理：识别方式为按面积且面积达到阈值。
pub fn palm_is_palm(area: f32, mode: &str, threshold: f32) -> bool {
    mode == "area" && threshold > 0.0 && area >= threshold
}

/// 接触矩形面积（宽 × 高，物理像素平方）；非法矩形返回 0。
pub fn contact_area(rect: (i32, i32, i32, i32)) -> f32 {
    let width = (rect.2 - rect.0).max(0) as f32;
    let height = (rect.3 - rect.1).max(0) as f32;
    width * height
}

/// 设置掌拒开关与面积阈值（界面每帧调用，回调据此判断）。
///
/// `enabled` 由界面按“笔迹模式 + 掌拒识别方式为按面积”得出：
/// 非笔迹模式下不拦截触点，触摸仍按普通指针处理。
pub fn set_settings(enabled: bool, threshold: f32) {
    ENABLED.store(enabled, Ordering::Relaxed);
    THRESHOLD.store(threshold.max(0.0).to_bits(), Ordering::Relaxed);
}

/// 当前阈值。
fn threshold() -> f32 {
    f32::from_bits(THRESHOLD.load(Ordering::Relaxed))
}

/// 取出全部待处理的手掌触点（按发生顺序）并清空缓冲。
pub fn drain() -> Vec<PalmSample> {
    match buffer().lock() {
        Ok(mut queue) => std::mem::take(&mut *queue),
        Err(_) => Vec::new(),
    }
}

/// 全局采样缓冲（子类化回调写入，界面线程读取）。
fn buffer() -> &'static Mutex<Vec<PalmSample>> {
    static BUFFER: OnceLock<Mutex<Vec<PalmSample>>> = OnceLock::new();
    BUFFER.get_or_init(|| Mutex::new(Vec::new()))
}

/// 已判定为手掌、后续消息需继续吞掉的 pointer id。
fn palm_ids() -> &'static Mutex<HashSet<u32>> {
    static IDS: OnceLock<Mutex<HashSet<u32>>> = OnceLock::new();
    IDS.get_or_init(|| Mutex::new(HashSet::new()))
}

/// 写入一条采样（缓冲锁不可用时丢弃，不影响界面）。
fn push_sample(sample: PalmSample) {
    if let Ok(mut queue) = buffer().lock() {
        // 长时间未取走时限制长度，避免异常场景无限增长
        if queue.len() >= 4096 {
            queue.clear();
        }
        queue.push(sample);
    }
}

/// 标记 / 取消标记手掌触点。
fn mark(id: u32, palm: bool) -> bool {
    match palm_ids().lock() {
        Ok(mut ids) => {
            if palm {
                ids.insert(id);
                true
            } else {
                ids.remove(&id);
                false
            }
        }
        Err(_) => false,
    }
}

/// 当前是否已被标记为手掌。
fn marked(id: u32) -> bool {
    palm_ids()
        .lock()
        .map(|ids| ids.contains(&id))
        .unwrap_or(false)
}

/// 掌拒状态机：定位窗口 → 挂接子类化 → 关闭时解除。
#[derive(Default)]
pub struct PalmGuard {
    /// 黑板窗口句柄（以 `isize` 保存，`HWND` 不是 `Send`）。
    hwnd: Option<isize>,
    /// 是否已成功挂接。
    installed: bool,
    /// 已尝试定位的次数。
    attempts: u32,
    /// 不可用原因（只处理一次）。
    unavailable: Option<&'static str>,
}

impl PalmGuard {
    /// 创建未挂接的掌拒。
    pub fn new() -> Self {
        Self::default()
    }

    /// 尝试挂接子类化；窗口尚未就绪时逐帧重试，超过上限后禁用。
    pub fn ensure_installed(&mut self) -> bool {
        if self.installed {
            return true;
        }
        if self.unavailable.is_some() {
            return false;
        }
        if self.attempts >= MAX_ATTEMPTS {
            self.disable("未能在限定帧数内定位黑板窗口");
            return false;
        }
        self.attempts += 1;

        let Some(hwnd) = find_window() else {
            return false;
        };
        // SAFETY: hwnd 来自本进程的黑板窗口；子类化过程只注册回调，不做其它假设。
        let attached = unsafe {
            let _ = RegisterTouchWindow(hwnd, REGISTER_TOUCH_WINDOW_FLAGS(0));
            SetWindowSubclass(hwnd, subclass_proc(), SUBCLASS_ID, 0).as_bool()
        };
        if !attached {
            self.disable("SetWindowSubclass 失败");
            return false;
        }

        self.hwnd = Some(hwnd.0 as isize);
        self.installed = true;
        self.attempts = 0;
        log::info!(
            "触屏掌拒已启用（按接触面积识别，阈值 {:.0} 物理像素²）",
            threshold()
        );
        true
    }

    /// 解除子类化并清空状态。
    pub fn uninstall(&mut self) {
        if let Some(raw) = self.hwnd.take() {
            let hwnd = HWND(raw as *mut core::ffi::c_void);
            // SAFETY: 句柄由本进程窗口提供，解除的是同一回调与 id。
            unsafe {
                let _ = RemoveWindowSubclass(hwnd, subclass_proc(), SUBCLASS_ID);
            }
            log::debug!("触屏掌拒已解除子类化");
        }
        self.installed = false;
        self.attempts = 0;
        self.unavailable = None;
        if let Ok(mut ids) = palm_ids().lock() {
            ids.clear();
        }
        if let Ok(mut queue) = buffer().lock() {
            queue.clear();
        }
    }

    /// 记录原因并禁用（只记录一次）。
    fn disable(&mut self, reason: &'static str) {
        if self.unavailable.is_some() {
            return;
        }
        self.unavailable = Some(reason);
        log::warn!("触屏掌拒不可用（{reason}），已禁用");
    }
}

/// 子类化回调：手掌触点吞掉消息，其余原样交给 winit。
unsafe extern "system" fn blackboard_subclass(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    if is_pointer_message(umsg) && swallow(hwnd, umsg, wparam) {
        return LRESULT(0);
    }
    // SAFETY: 参数由系统传入，原样转发给 winit 的处理链。
    unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
}

/// 回调函数指针（每次取同一函数地址，便于解除挂接）。
fn subclass_proc() -> SUBCLASSPROC {
    Some(blackboard_subclass)
}

/// 是否是需要拦截的指针消息。
fn is_pointer_message(umsg: u32) -> bool {
    matches!(
        umsg,
        WM_POINTERDOWN | WM_POINTERUPDATE | WM_POINTERUP | WM_POINTERCAPTURECHANGED
    )
}

/// 判断当前消息是否属于手掌触点；是则记录采样并返回 `true`（吞掉消息）。
fn swallow(hwnd: HWND, umsg: u32, wparam: WPARAM) -> bool {
    if !ENABLED.load(Ordering::Relaxed) {
        return false;
    }
    // 低 16 位为 pointer id
    let id = (wparam.0 & 0xFFFF) as u32;
    if id == 0 {
        return false;
    }
    let phase = match umsg {
        WM_POINTERDOWN => PalmPhase::Down,
        WM_POINTERUPDATE => PalmPhase::Update,
        _ => PalmPhase::Up,
    };

    if marked(id) {
        if let Some(point) = client_point(hwnd, id) {
            push_sample(PalmSample {
                x: point.x,
                y: point.y,
                phase,
            });
        }
        if phase == PalmPhase::Up {
            mark(id, false);
        }
        return true;
    }
    // 只有按下的触点需要重新判断是否手掌，后续由 id 标记接管
    if phase != PalmPhase::Down {
        return false;
    }
    let Some(area) = touch_area(id) else {
        return false;
    };
    if !palm_is_palm(area, "area", threshold()) {
        return false;
    }
    mark(id, true);
    if let Some(point) = client_point(hwnd, id) {
        push_sample(PalmSample {
            x: point.x,
            y: point.y,
            phase,
        });
    }
    log::debug!("识别到手掌触点（面积 {area:.0}），按橡皮处理");
    true
}

/// 触摸指针的接触面积（物理像素平方）；非触摸指针返回 `None`。
fn touch_area(id: u32) -> Option<f32> {
    let mut info = POINTER_INFO::default();
    // SAFETY: 输出结构在栈上且大小正确。
    unsafe { GetPointerInfo(id, &mut info) }.ok()?;
    if info.pointerType != PT_TOUCH {
        return None;
    }
    let mut touch = POINTER_TOUCH_INFO::default();
    // SAFETY: 同上，仅写入栈上结构。
    unsafe { GetPointerTouchInfo(id, &mut touch) }.ok()?;
    let rect = touch.rcContact;
    Some(contact_area((rect.left, rect.top, rect.right, rect.bottom)))
}

/// 指针位置的客户区物理坐标。
fn client_point(hwnd: HWND, id: u32) -> Option<POINT> {
    let mut info = POINTER_INFO::default();
    // SAFETY: 输出结构在栈上且大小正确。
    unsafe { GetPointerInfo(id, &mut info) }.ok()?;
    if info.pointerType != PT_TOUCH {
        return None;
    }
    let mut point = POINT {
        x: info.ptPixelLocation.x,
        y: info.ptPixelLocation.y,
    };
    // SAFETY: `point` 为栈上有效 POINT，系统只读屏幕坐标并写回客户区坐标。
    if !unsafe { ScreenToClient(hwnd, &mut point) }.as_bool() {
        return None;
    }
    Some(point)
}

/// 按标题定位本进程的黑板窗口。
fn find_window() -> Option<HWND> {
    let title = windows::core::HSTRING::from(WINDOW_TITLE);
    // SAFETY: 仅查询窗口，类名为空表示不限；标题在调用期间有效。
    let hwnd = unsafe { FindWindowW(windows::core::PCWSTR::null(), &title) }.ok()?;
    let mut process = 0u32;
    // SAFETY: 输出参数指向栈上 u32。
    unsafe { GetWindowThreadProcessId(hwnd, Some(std::ptr::addr_of_mut!(process))) };
    // SAFETY: 无参数、无副作用的查询。
    let current = unsafe { GetCurrentProcessId() };
    if process != current {
        // 同名窗口属于其它进程，不能挂接
        return None;
    }
    Some(hwnd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palm_detection_requires_area_mode_and_threshold() {
        assert!(!palm_is_palm(10_000.0, "off", 400.0), "关闭时不识别手掌");
        assert!(!palm_is_palm(399.0, "area", 400.0), "低于阈值不是手掌");
        assert!(palm_is_palm(400.0, "area", 400.0), "达到阈值即手掌");
        assert!(palm_is_palm(5_000.0, "area", 400.0));
        assert!(!palm_is_palm(5_000.0, "area", 0.0), "阈值非法时不识别");
    }

    #[test]
    fn contact_area_multiplies_contact_size() {
        assert_eq!(contact_area((0, 0, 20, 20)), 400.0);
        assert_eq!(contact_area((10, 10, 40, 50)), 1200.0);
        // 非法矩形按 0 处理，不会出现负面积
        assert_eq!(contact_area((40, 40, 10, 10)), 0.0);
        assert_eq!(contact_area((0, 0, 0, 0)), 0.0);
    }

    #[test]
    fn sample_converts_physical_pixels_to_points() {
        let sample = PalmSample {
            x: 200,
            y: 100,
            phase: PalmPhase::Down,
        };
        assert_eq!(sample.canvas_point(2.0, Vec2::ZERO), pos2(100.0, 50.0));
        assert_eq!(
            sample.canvas_point(1.0, Vec2::new(20.0, 30.0)),
            pos2(180.0, 70.0)
        );
        // ppp 非法时按 1 处理，不会出现除零
        assert_eq!(sample.canvas_point(0.0, Vec2::ZERO), pos2(200.0, 100.0));
    }

    #[test]
    fn buffer_drains_once() {
        // 清空可能残留的采样，避免与其它用例互相影响
        drain();
        for (index, phase) in [
            PalmPhase::Down,
            PalmPhase::Update,
            PalmPhase::Update,
            PalmPhase::Up,
        ]
        .into_iter()
        .enumerate()
        {
            push_sample(PalmSample {
                x: index as i32,
                y: 0,
                phase,
            });
        }
        let samples = drain();
        assert_eq!(samples.len(), 4);
        assert_eq!(samples[0].phase, PalmPhase::Down);
        assert_eq!(samples[3].phase, PalmPhase::Up);
        assert!(drain().is_empty(), "取出后缓冲应清空");
    }

    #[test]
    fn settings_toggle_threshold() {
        set_settings(true, 1234.0);
        assert!(ENABLED.load(Ordering::Relaxed));
        assert_eq!(threshold(), 1234.0);
        set_settings(false, 1234.0);
        assert!(!ENABLED.load(Ordering::Relaxed));
        // 复位默认值，避免影响其它用例
        set_settings(true, DEFAULT_THRESHOLD);
    }

    #[test]
    fn pointer_messages_are_recognized() {
        assert!(is_pointer_message(WM_POINTERDOWN));
        assert!(is_pointer_message(WM_POINTERUPDATE));
        assert!(is_pointer_message(WM_POINTERUP));
        assert!(is_pointer_message(WM_POINTERCAPTURECHANGED));
        assert!(!is_pointer_message(0x0201), "鼠标消息不拦截");
    }
}
