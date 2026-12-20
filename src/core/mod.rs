//! 核心服务集合。
//!
//! 所有模块统一通过这里访问路径、配置、日志、历史记录、字体、开机自启、
//! 单实例、网络、主题与窗口定位能力，避免各自实现一套规则。
//!
//! 这些接口由后续任务（管理器与各模块）调用，当前占位阶段允许暂未使用。

#![allow(dead_code)]

pub mod autostart;
pub mod config;
pub mod crash;
pub mod fonts;
pub mod history;
pub mod http;
pub mod logging;
pub mod migrate;
pub mod module;
pub mod paths;
pub mod single_instance;
pub mod theme;
pub mod update;
pub mod window;

/// 程序版本，唯一来源为 `Cargo.toml`。
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
