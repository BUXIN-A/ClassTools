//! 通用界面模块：控件、图标、schema 表单、浮窗辅助、管理器窗口与更新窗口。
//!
//! 其中 schema 表单与浮窗辅助主要供后续任务（倒计时、一文、新闻、班级工具）
//! 复用，允许当前阶段暂时未被引用。

#![allow(dead_code)]

pub mod floating;
pub mod icons;
pub mod layout_check;
pub mod manager;
pub mod schema;
pub mod update;
pub mod widgets;
