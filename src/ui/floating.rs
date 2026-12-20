//! 浮窗辅助：统一创建带独立视口的模块窗口（倒计时、一文、新闻、班级工具）。
//!
//! 每个浮窗必须使用**唯一**的视口 id（[`FloatingWindow::id`]），
//! 否则 egui 会复用同一个原生窗口。透明浮窗内部使用无边框透明 Frame，
//! 具体清屏色由 `App::clear_color` 统一决定，调用方不要再填充背景。

use egui::{Color32, Context, Pos2, Vec2, ViewportBuilder, ViewportId};

use crate::core::theme;

/// 浮窗描述。
pub struct FloatingWindow {
    /// 视口唯一标识（字符串形式，建议 `模块名.窗口名`）。
    pub id: &'static str,
    /// 窗口标题。
    pub title: String,
    /// 初始尺寸（逻辑像素）。
    pub size: Vec2,
    /// 是否使用透明背景。
    pub transparent: bool,
    /// 是否显示系统标题栏与边框。
    pub decorations: bool,
    /// 是否始终置顶。
    pub always_on_top: bool,
    /// 是否允许用户调整大小。
    pub resizable: bool,
    /// 初始位置（`None` 表示由系统决定）。
    pub position: Option<Pos2>,
    /// 是否在任务栏显示。
    pub taskbar: bool,
}

impl FloatingWindow {
    /// 以 id 与标题创建默认描述（带边框、可调整大小、不透明）。
    pub fn new(id: &'static str, title: impl Into<String>, size: Vec2) -> Self {
        Self {
            id,
            title: title.into(),
            size,
            transparent: false,
            decorations: true,
            always_on_top: false,
            resizable: true,
            position: None,
            taskbar: true,
        }
    }

    /// 设置透明背景（无边框窗口常用）。
    pub fn transparent(mut self, transparent: bool) -> Self {
        self.transparent = transparent;
        self
    }

    /// 设置是否显示系统边框。
    pub fn decorations(mut self, decorations: bool) -> Self {
        self.decorations = decorations;
        self
    }

    /// 设置是否始终置顶。
    pub fn always_on_top(mut self, always_on_top: bool) -> Self {
        self.always_on_top = always_on_top;
        self
    }

    /// 设置是否允许调整大小。
    pub fn resizable(mut self, resizable: bool) -> Self {
        self.resizable = resizable;
        self
    }

    /// 设置初始位置。
    pub fn position(mut self, position: Pos2) -> Self {
        self.position = Some(position);
        self
    }

    /// 设置是否在任务栏显示。
    pub fn taskbar(mut self, taskbar: bool) -> Self {
        self.taskbar = taskbar;
        self
    }
}

/// 立即视口绘制浮窗内容。
///
/// 每次需要显示时调用一次；不需要显示时直接不调用（视口随之关闭）。
pub fn show(ctx: &Context, spec: &FloatingWindow, add: impl FnOnce(&Context, &mut egui::Ui)) {
    let mut builder = ViewportBuilder::default()
        .with_title(spec.title.clone())
        .with_inner_size(spec.size)
        .with_resizable(spec.resizable)
        .with_taskbar(spec.taskbar)
        .with_transparent(spec.transparent)
        .with_decorations(spec.decorations);

    if spec.always_on_top {
        builder = builder.with_always_on_top();
    }
    if let Some(position) = spec.position {
        builder = builder.with_position(position);
    }

    let frame = if spec.transparent {
        egui::Frame::NONE.fill(Color32::TRANSPARENT)
    } else {
        egui::Frame::NONE.fill(theme::BACKGROUND)
    };

    let mut add = Some(add);
    ctx.show_viewport_immediate(
        ViewportId::from_hash_of(spec.id),
        builder,
        move |ctx, _class| {
            if let Some(add) = add.take() {
                egui::CentralPanel::default()
                    .frame(frame)
                    .show(ctx, |ui| add(ctx, ui));
            }
        },
    );
}
