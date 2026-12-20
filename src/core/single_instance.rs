//! 单实例：命名互斥体 + 命名事件。
//!
//! 第一个实例持有互斥体 `Local\ClassTools_SingleInstance_Mutex`，
//! 并创建自动复位事件 `Local\ClassTools_SingleInstance_Event`；
//! 重复启动时通过事件通知已运行实例，然后立即退出。

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_OBJECT_0,
};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, EVENT_MODIFY_STATE, OpenEventW, SetEvent, WaitForSingleObject,
};
use windows::core::w;

/// 互斥体名称。
const MUTEX_NAME: windows::core::PCWSTR = w!(r"Local\ClassTools_SingleInstance_Mutex");
/// 事件名称。
const EVENT_NAME: windows::core::PCWSTR = w!(r"Local\ClassTools_SingleInstance_Event");

/// 单实例句柄，Drop 时关闭。
pub struct SingleInstance {
    mutex: HANDLE,
    event: HANDLE,
}

impl SingleInstance {
    /// 是否有其他实例请求唤醒（非阻塞查询）。
    pub fn poll_activate(&self) -> bool {
        // SAFETY: 事件句柄由本实例创建并持有，调用期间保持有效。
        let result = unsafe { WaitForSingleObject(self.event, 0) };
        result == WAIT_OBJECT_0
    }
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        // SAFETY: 两个句柄都由本实例创建，且只在此处关闭一次。
        unsafe {
            let _ = CloseHandle(self.event);
            let _ = CloseHandle(self.mutex);
        }
    }
}

/// 尝试成为唯一实例。
///
/// 已存在实例时通知其唤醒并返回 `None`。
pub fn acquire() -> Option<SingleInstance> {
    // SAFETY: 名称是以 0 结尾的字面量；句柄创建后由本函数接管所有权。
    let mutex = unsafe { CreateMutexW(None, true, MUTEX_NAME) };
    let Ok(mutex) = mutex else {
        // 创建失败时不阻塞启动，按首个实例处理
        return None;
    };

    // SAFETY: GetLastError 只读取线程错误码，无额外约束。
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        // SAFETY: 事件名固定，打开失败说明对方尚未创建，忽略错误即可。
        if let Ok(event) = unsafe { OpenEventW(EVENT_MODIFY_STATE, false, EVENT_NAME) } {
            // SAFETY: 句柄由 OpenEventW 返回且有效。
            unsafe {
                let _ = SetEvent(event);
                let _ = CloseHandle(event);
            }
        }
        // SAFETY: 未能成为唯一实例，关闭刚拿到的互斥体句柄。
        unsafe {
            let _ = CloseHandle(mutex);
        }
        return None;
    }

    // 自动复位事件：通知一次后自动回到无信号状态
    // SAFETY: 名称是以 0 结尾的字面量，不继承句柄。
    let event = unsafe { CreateEventW(None, false, false, EVENT_NAME) };
    let Ok(event) = event else {
        // SAFETY: 事件创建失败时释放互斥体，避免资源泄漏。
        unsafe {
            let _ = CloseHandle(mutex);
        }
        return None;
    };

    Some(SingleInstance { mutex, event })
}
