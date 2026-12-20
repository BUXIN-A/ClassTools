//! 业务模块（倒计时、一文、新闻、班级工具）与静态注册表。
//!
//! 每个模块一个目录，只依赖 `core` 提供的服务，互不引用；
//! 管理器通过 [`registry::create_modules`] 取得全部模块并统一驱动。

pub mod article;
pub mod class_tools;
pub mod countdown;
pub mod news;
pub mod registry;
