//! 透明圆形悬浮球：原生分层窗口绘制、拖动定位与环形展开工具图标。
//!
//! 为什么不用 egui 视口：wgpu 在本机的 Vulkan 与 DX12 后端都不保证 surface 的
//! alpha 合成（打开透明背景后会呈现为实心黑块）。这里改用 Win32 分层窗口
//! （`WS_EX_LAYERED` + `UpdateLayeredWindow` 每像素 alpha）：在 CPU 上生成
//! 32 位 top-down DIB（BGRA、预乘 alpha）后交给系统合成，圆外与图标外像素
//! alpha 恒为 0，因此没有黑底；分层窗口的 alpha=0 区域由系统自动点击穿透。
//!
//! 本文件只做三件事：
//! 1. 几何（[`geometry`]）：所有尺寸按球直径等比缩放，收起窗口 = 直径，
//!    展开窗口 = 直径 × 3.875，环半径 = 直径 × 1.375，工具图标 = 直径 × 0.75；
//! 2. 渲染（[`render_frame`]）：球体读 `assets/icon_ball.png` 并做圆形蒙版，
//!    工具图标为圆形底板 + 白色矢量图标；圆外像素 alpha 保持 0；
//! 3. 命中测试（[`hit_test`]）与位置换算（[`clamp_ball_position`] 等）。
//!
//! 窗口创建、消息循环与呈现由 [`super::ball_native`] 负责。

use egui::{Context, Pos2, Rect, Vec2, pos2};

use crate::core::theme;
use crate::core::window::clamp_to_work_area;

use super::ball_native::{BallFrameSpec, NativeWindow};
use super::config::{BALL_OPACITY_RANGE, BALL_SIZE_RANGE, BallConfig};

/// 基准球直径（逻辑像素），也是配置缺省值。
pub const COLLAPSED_SIZE: f32 = 64.0;
/// 基准展开窗口边长（逻辑像素）。
pub const EXPANDED_SIZE: f32 = 248.0;
/// 基准工具图标直径（逻辑像素）。
const TOOL_DIAMETER: f32 = 48.0;
/// 基准环形展开半径（逻辑像素）。
const RING_RADIUS: f32 = 88.0;
/// 默认位置距工作区右边缘的距离。
const EDGE_MARGIN: f32 = 24.0;
/// 允许点击工具图标的最小展开进度。
const INTERACTIVE_PROGRESS: f32 = 0.6;
/// 动画进行中的判定阈值（低于该进度即视为完全收起）。
const ANIMATED_PROGRESS: f32 = 0.001;
/// 程序图标（编译期嵌入，作为悬浮球图标的兜底）。
const ICON_SOURCE: &[u8] = include_bytes!("../../../assets/icon.png");
/// 悬浮球专用图标（圆形、边缘透明）。
const BALL_ICON_SOURCE: &[u8] = include_bytes!("../../../assets/icon_ball.png");

/// 悬浮球可展开的班级工具。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    /// 班级抽取。
    Picker,
    /// 黑板。
    Blackboard,
}

impl Tool {
    /// 工具显示名（悬停提示与管理器开关共用）。
    pub fn label(self) -> &'static str {
        match self {
            Self::Picker => "班级抽取",
            Self::Blackboard => "黑板",
        }
    }

    /// 工具图标底板颜色。
    fn color(self) -> (u8, u8, u8) {
        match self {
            Self::Picker => (theme::ACCENT.r(), theme::ACCENT.g(), theme::ACCENT.b()),
            Self::Blackboard => (0x20, 0x46, 0x3A),
        }
    }
}

/// 悬浮球产生的事件（由模块每帧取走）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BallEvent {
    /// 点击了工具图标，请求打开对应工具。
    Open(Tool),
    /// 拖动结束，收起状态的球窗口左上角已变化（逻辑像素）。
    Moved(Pos2),
}

/// 按球直径推导的全部尺寸（逻辑像素）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geometry {
    /// 球体直径，同时是收起状态的窗口边长。
    pub ball: f32,
    /// 展开状态的窗口边长。
    pub expanded: f32,
    /// 工具图标分布的圆周半径。
    pub ring: f32,
    /// 工具图标直径。
    pub tool: f32,
}

/// 由配置的球直径推导几何尺寸（尺寸先夹到合法范围）。
pub fn geometry(size: f32) -> Geometry {
    let ball = size.clamp(BALL_SIZE_RANGE.0, BALL_SIZE_RANGE.1);
    let scale = ball / COLLAPSED_SIZE;
    Geometry {
        ball,
        expanded: EXPANDED_SIZE * scale,
        ring: RING_RADIUS * scale,
        tool: TOOL_DIAMETER * scale,
    }
}

/// 命中结果。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Hit {
    /// 空白（分层窗口的透明像素会被系统穿透，通常收不到点击）。
    #[default]
    None,
    /// 球体。
    Ball,
    /// 展开环中的第 `index` 个工具。
    Tool(usize),
}

/// 渲染画布边长（物理像素）：动画期间使用展开尺寸，完全收起后缩回球直径。
pub fn canvas_side(geometry: Geometry, ppp: f32, progress: f32) -> u32 {
    let logical = if progress > ANIMATED_PROGRESS {
        geometry.expanded
    } else {
        geometry.ball
    };
    (logical * ppp.max(0.05)).round().max(1.0) as u32
}

/// 窗口左上角（物理像素）：以球心为锚点，展开时向四周扩张。
pub fn window_origin(geometry: Geometry, ppp: f32, progress: f32, collapsed: Pos2) -> (i32, i32) {
    let side = canvas_side(geometry, ppp, progress) as f32;
    let ball = (geometry.ball * ppp.max(0.05)).round().max(1.0);
    let (left, top) = points_to_physical(collapsed, ppp);
    let origin = expanded_position(
        pos2(left as f32, top as f32),
        Vec2::splat(ball),
        Vec2::splat(side),
    );
    (origin.x.round() as i32, origin.y.round() as i32)
}

/// 解码后的悬浮球图标（RGBA，非预乘）。
pub struct IconBitmap {
    /// 边长（正方形）。
    pub side: u32,
    /// 像素数据（RGBA，自上而下）。
    pub pixels: Vec<u8>,
}

impl IconBitmap {
    /// 读取指定像素，越界时返回全透明。
    fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        if x >= self.side || y >= self.side {
            return [0, 0, 0, 0];
        }
        let index = ((y * self.side + x) * 4) as usize;
        match self.pixels.get(index..index + 4) {
            Some(slice) => [slice[0], slice[1], slice[2], slice[3]],
            None => [0, 0, 0, 0],
        }
    }
}

/// 解码内嵌图标并缩放到 `side` 边长；两张内嵌图都不可用时返回 `None`。
pub fn load_icon(side: u32) -> Option<IconBitmap> {
    let side = side.max(1);
    let source =
        decode(BALL_ICON_SOURCE, "悬浮球图标").or_else(|| decode(ICON_SOURCE, "程序图标"))?;
    let resized =
        image::imageops::resize(&source, side, side, image::imageops::FilterType::Lanczos3);
    Some(IconBitmap {
        side,
        pixels: resized.into_raw(),
    })
}

/// 解码内嵌 PNG，失败时记录一次警告。
fn decode(bytes: &[u8], name: &str) -> Option<image::RgbaImage> {
    match image::load_from_memory(bytes) {
        Ok(image) => Some(image.to_rgba8()),
        Err(err) => {
            log::warn!("{name}解码失败：{err}");
            None
        }
    }
}

/// 一帧的渲染结果：BGRA 预乘 alpha、自上而下（可直接写入 DIB）。
pub struct Frame {
    /// 边长（正方形，物理像素）。
    pub side: u32,
    /// 像素数据。
    pub pixels: Vec<u8>,
}

impl Frame {
    /// 指定像素的 alpha 值（越界返回 0）。
    #[cfg(test)]
    pub fn alpha_at(&self, x: u32, y: u32) -> u8 {
        self.premultiplied(x, y)[3]
    }

    /// 指定像素的 BGRA 值（越界返回全透明）。
    #[cfg(test)]
    pub fn premultiplied(&self, x: u32, y: u32) -> [u8; 4] {
        if x >= self.side || y >= self.side {
            return [0, 0, 0, 0];
        }
        let index = ((y * self.side + x) * 4) as usize;
        match self.pixels.get(index..index + 4) {
            Some(slice) => [slice[0], slice[1], slice[2], slice[3]],
            None => [0, 0, 0, 0],
        }
    }
}

/// 渲染一帧所需的全部输入。
pub struct RenderInput<'a> {
    /// 几何尺寸（逻辑像素）。
    pub geometry: Geometry,
    /// 缩放比例。
    pub ppp: f32,
    /// 展开进度（0 收起，1 展开）。
    pub progress: f32,
    /// 不透明度（0.5–1.0）。
    pub opacity: f32,
    /// 参与展开环的工具。
    pub tools: &'a [Tool],
    /// 当前悬停目标。
    pub hover: Hit,
    /// 球体图标，缺失时用强调色圆兜底。
    pub icon: Option<&'a IconBitmap>,
}

/// 渲染一帧：球体 + 环形工具图标，圆外与图标外像素 alpha 保持 0。
pub fn render_frame(input: &RenderInput<'_>) -> Frame {
    let side = canvas_side(input.geometry, input.ppp, input.progress);
    let mut canvas = Canvas::new(side);
    let center = side as f32 * 0.5;
    let opacity = input
        .opacity
        .clamp(BALL_OPACITY_RANGE.0, BALL_OPACITY_RANGE.1);
    let ball_px = input.geometry.ball * input.ppp.max(0.05);

    paint_ball(
        &mut canvas,
        center,
        ball_px,
        opacity,
        input.icon,
        matches!(input.hover, Hit::Ball),
    );

    let progress = input.progress.clamp(0.0, 1.0);
    if progress > ANIMATED_PROGRESS && !input.tools.is_empty() {
        let radius = input.geometry.ring * input.ppp.max(0.05);
        let diameter = input.geometry.tool * input.ppp.max(0.05);
        for (index, offset) in ring_offsets(input.tools.len(), radius)
            .into_iter()
            .enumerate()
        {
            let tool = input.tools[index];
            let position = (center + offset.x * progress, center + offset.y * progress);
            paint_tool(
                &mut canvas,
                position,
                diameter,
                tool,
                input.hover == Hit::Tool(index),
                progress,
            );
        }
    }

    Frame {
        side,
        pixels: canvas.pixels,
    }
}

/// 命中测试：`point` 为相对窗口左上角的物理像素坐标。
pub fn hit_test(
    geometry: Geometry,
    ppp: f32,
    progress: f32,
    tools: &[Tool],
    point: (f32, f32),
) -> Hit {
    let side = canvas_side(geometry, ppp, progress) as f32;
    let center = (side * 0.5, side * 0.5);
    let ppp = ppp.max(0.05);
    let dx = point.0 - center.0;
    let dy = point.1 - center.1;

    // 展开到可点击进度后先判断工具图标（它们位于球体外侧）
    if progress >= INTERACTIVE_PROGRESS {
        let radius = geometry.ring * ppp;
        let tool_radius = geometry.tool * ppp * 0.5;
        for (index, offset) in ring_offsets(tools.len(), radius).into_iter().enumerate() {
            let cx = center.0 + offset.x * progress;
            let cy = center.1 + offset.y * progress;
            let tx = point.0 - cx;
            let ty = point.1 - cy;
            if (tx * tx + ty * ty).sqrt() <= tool_radius {
                return Hit::Tool(index);
            }
        }
    }

    let ball_radius = geometry.ball * ppp * 0.5;
    if (dx * dx + dy * dy).sqrt() <= ball_radius {
        return Hit::Ball;
    }
    Hit::None
}

/// 环形展开偏移：从 12 点方向开始顺时针均匀分布。
///
/// 屏幕坐标 y 轴向下，因此起始角度取 `-π/2`（正上方），
/// 角度递增即为顺时针方向。
pub fn ring_offsets(count: usize, radius: f32) -> Vec<Vec2> {
    if count == 0 {
        return Vec::new();
    }
    let step = std::f32::consts::TAU / count as f32;
    (0..count)
        .map(|index| {
            let angle = -std::f32::consts::FRAC_PI_2 + step * index as f32;
            Vec2::new(angle.cos() * radius, angle.sin() * radius)
        })
        .collect()
}

/// 把球窗口位置夹回工作区（窗口大于工作区时贴左上角）。
pub fn clamp_ball_position(pos: Pos2, size: Vec2, work: Rect) -> Pos2 {
    clamp_to_work_area(pos, size, work)
}

/// 由收起状态位置推导展开状态位置：保持球心（窗口中心）不动。
pub fn expanded_position(collapsed_pos: Pos2, collapsed_size: Vec2, expanded_size: Vec2) -> Pos2 {
    collapsed_pos + (collapsed_size - expanded_size) * 0.5
}

/// 默认位置：主屏工作区右下角，距右/下边缘 [`EDGE_MARGIN`]。
///
/// 放在右下角可避开默认位于顶部居中的倒计时与右侧居中/左侧的一文、新闻小窗。
pub fn default_position(work: Rect, size: f32) -> Pos2 {
    let size = size.clamp(BALL_SIZE_RANGE.0, BALL_SIZE_RANGE.1);
    let pos = pos2(
        work.right() - size - EDGE_MARGIN,
        work.bottom() - size - EDGE_MARGIN,
    );
    clamp_ball_position(pos, Vec2::splat(size), work)
}

/// 主显示器工作区（逻辑像素 points）。
pub fn work_area_points(ppp: f32) -> Rect {
    let ppp = ppp.max(0.05);
    let physical = crate::core::window::primary_work_area();
    let min = pos2(physical.left() / ppp, physical.top() / ppp);
    let max = pos2(physical.right() / ppp, physical.bottom() / ppp);
    if max.x > min.x && max.y > min.y {
        Rect::from_min_max(min, max)
    } else {
        Rect::from_min_max(pos2(0.0, 0.0), pos2(1920.0, 1080.0))
    }
}

/// 物理像素坐标换算为逻辑像素。
pub fn physical_to_points(x: f32, y: f32, ppp: f32) -> Pos2 {
    let ppp = ppp.max(0.05);
    pos2(x / ppp, y / ppp)
}

/// 逻辑像素坐标换算为物理像素。
pub fn points_to_physical(pos: Pos2, ppp: f32) -> (i32, i32) {
    let ppp = ppp.max(0.05);
    ((pos.x * ppp).round() as i32, (pos.y * ppp).round() as i32)
}

/// 收起状态位置：配置缺坐标时取默认位置，并夹回工作区。
fn collapsed_position(cfg: &BallConfig, geometry: Geometry, work: Rect) -> Pos2 {
    let Some((x, y)) = cfg.x.zip(cfg.y) else {
        return default_position(work, geometry.ball);
    };
    clamp_ball_position(pos2(x, y), Vec2::splat(geometry.ball), work)
}

/// 预乘 alpha 的颜色（各分量 0–1）。
#[derive(Clone, Copy)]
struct Premul {
    /// 红（已乘 alpha）。
    r: f32,
    /// 绿（已乘 alpha）。
    g: f32,
    /// 蓝（已乘 alpha）。
    b: f32,
    /// alpha。
    a: f32,
}

impl Premul {
    /// 由不透明颜色与 alpha 构造预乘颜色。
    fn new(rgb: (u8, u8, u8), alpha: f32) -> Self {
        let a = alpha.clamp(0.0, 1.0);
        Self {
            r: f32::from(rgb.0) / 255.0 * a,
            g: f32::from(rgb.1) / 255.0 * a,
            b: f32::from(rgb.2) / 255.0 * a,
            a,
        }
    }

    /// 白色 + 指定 alpha。
    fn white(alpha: f32) -> Self {
        Self::new((255, 255, 255), alpha)
    }

    /// 由未预乘的 RGBA（0–255）构造预乘颜色。
    fn from_rgba(rgba: [u8; 4], alpha: f32) -> Self {
        let a = f32::from(rgba[3]) / 255.0 * alpha.clamp(0.0, 1.0);
        Self {
            r: f32::from(rgba[0]) / 255.0 * a,
            g: f32::from(rgba[1]) / 255.0 * a,
            b: f32::from(rgba[2]) / 255.0 * a,
            a,
        }
    }
}

/// CPU 画布：BGRA 预乘 alpha，索引为 `(y * side + x) * 4`。
struct Canvas {
    /// 边长。
    side: u32,
    /// BGRA 像素。
    pixels: Vec<u8>,
}

impl Canvas {
    /// 全透明画布。
    fn new(side: u32) -> Self {
        Self {
            side,
            pixels: vec![0u8; side as usize * side as usize * 4],
        }
    }

    /// 用预乘颜色覆盖像素（球体是最底层，直接写入即可）。
    fn put(&mut self, x: i32, y: i32, color: Premul) {
        if x < 0 || y < 0 {
            return;
        }
        let (x, y) = (x as u32, y as u32);
        if x >= self.side || y >= self.side {
            return;
        }
        let index = ((y * self.side + x) * 4) as usize;
        if index + 4 > self.pixels.len() {
            return;
        }
        let bytes = [
            (color.b * 255.0).round().clamp(0.0, 255.0) as u8,
            (color.g * 255.0).round().clamp(0.0, 255.0) as u8,
            (color.r * 255.0).round().clamp(0.0, 255.0) as u8,
            (color.a * 255.0).round().clamp(0.0, 255.0) as u8,
        ];
        self.pixels[index..index + 4].copy_from_slice(&bytes);
    }

    /// 把预乘颜色按覆盖率混入像素。
    fn blend(&mut self, x: i32, y: i32, color: Premul, coverage: f32) {
        if x < 0 || y < 0 {
            return;
        }
        let (x, y) = (x as u32, y as u32);
        if x >= self.side || y >= self.side {
            return;
        }
        let k = coverage.clamp(0.0, 1.0);
        if k <= 0.0 {
            return;
        }
        let index = ((y * self.side + x) * 4) as usize;
        if index + 4 > self.pixels.len() {
            return;
        }
        let keep = 1.0 - color.a * k;
        // 缓冲区是 BGRA 顺序，蓝色写在最低字节
        let source = [
            (color.b * k * 255.0, 0usize),
            (color.g * k * 255.0, 1usize),
            (color.r * k * 255.0, 2usize),
            (color.a * k * 255.0, 3usize),
        ];
        for (value, channel) in source {
            let old = f32::from(self.pixels[index + channel]);
            self.pixels[index + channel] = (value + old * keep).round().clamp(0.0, 255.0) as u8;
        }
    }

    /// 实心圆（1 像素抗锯齿）。
    fn disc(&mut self, cx: f32, cy: f32, radius: f32, color: Premul) {
        if radius <= 0.0 {
            return;
        }
        let min_x = (cx - radius - 1.0).floor() as i32;
        let max_x = (cx + radius + 1.0).ceil() as i32;
        let min_y = (cy - radius - 1.0).floor() as i32;
        let max_y = (cy + radius + 1.0).ceil() as i32;
        for y in min_y..=max_y {
            for x in min_x..=max_x {
                let dx = x as f32 + 0.5 - cx;
                let dy = y as f32 + 0.5 - cy;
                let coverage = radius + 0.5 - (dx * dx + dy * dy).sqrt();
                self.blend(x, y, color, coverage);
            }
        }
    }

    /// 圆环（`width` 为线宽）。
    fn ring(&mut self, cx: f32, cy: f32, radius: f32, width: f32, color: Premul) {
        let width = width.max(0.35);
        let outer = radius + width * 0.5 + 1.0;
        let min_x = (cx - outer).floor() as i32;
        let max_x = (cx + outer).ceil() as i32;
        let min_y = (cy - outer).floor() as i32;
        let max_y = (cy + outer).ceil() as i32;
        for y in min_y..=max_y {
            for x in min_x..=max_x {
                let dx = x as f32 + 0.5 - cx;
                let dy = y as f32 + 0.5 - cy;
                let distance = (dx * dx + dy * dy).sqrt();
                let coverage = width * 0.5 + 0.5 - (distance - radius).abs();
                self.blend(x, y, color, coverage);
            }
        }
    }

    /// 线段（圆头，`width` 为线宽）。
    fn segment(&mut self, from: (f32, f32), to: (f32, f32), width: f32, color: Premul) {
        let half = (width * 0.5).max(0.35);
        let min_x = (from.0.min(to.0) - half - 1.0).floor() as i32;
        let max_x = (from.0.max(to.0) + half + 1.0).ceil() as i32;
        let min_y = (from.1.min(to.1) - half - 1.0).floor() as i32;
        let max_y = (from.1.max(to.1) + half + 1.0).ceil() as i32;
        for y in min_y..=max_y {
            for x in min_x..=max_x {
                let distance = point_segment_distance((x as f32 + 0.5, y as f32 + 0.5), from, to);
                self.blend(x, y, color, half + 0.5 - distance);
            }
        }
    }

    /// 折线（逐段绘制）。
    fn polyline(&mut self, points: &[(f32, f32)], width: f32, color: Premul) {
        for pair in points.windows(2) {
            self.segment(pair[0], pair[1], width, color);
        }
    }

    /// 矩形描边。
    fn rect_stroke(&mut self, min: (f32, f32), max: (f32, f32), width: f32, color: Premul) {
        self.segment((min.0, min.1), (max.0, min.1), width, color);
        self.segment((max.0, min.1), (max.0, max.1), width, color);
        self.segment((max.0, max.1), (min.0, max.1), width, color);
        self.segment((min.0, max.1), (min.0, min.1), width, color);
    }
}

/// 点到线段的最短距离。
fn point_segment_distance(point: (f32, f32), from: (f32, f32), to: (f32, f32)) -> f32 {
    let dx = to.0 - from.0;
    let dy = to.1 - from.1;
    let length_squared = dx * dx + dy * dy;
    if length_squared <= f32::EPSILON {
        return ((point.0 - from.0).powi(2) + (point.1 - from.1).powi(2)).sqrt();
    }
    let t = (((point.0 - from.0) * dx + (point.1 - from.1) * dy) / length_squared).clamp(0.0, 1.0);
    let cx = from.0 + dx * t;
    let cy = from.1 + dy * t;
    ((point.0 - cx).powi(2) + (point.1 - cy).powi(2)).sqrt()
}

/// 球体：图标圆形蒙版 + 不透明度，悬停时加一圈细白边。
fn paint_ball(
    canvas: &mut Canvas,
    center: f32,
    diameter: f32,
    opacity: f32,
    icon: Option<&IconBitmap>,
    hovered: bool,
) {
    let radius = diameter * 0.5;
    if radius < 0.5 {
        return;
    }
    let alpha = opacity.clamp(BALL_OPACITY_RANGE.0, BALL_OPACITY_RANGE.1);

    match icon {
        Some(icon) => {
            let min_x = (center - radius - 1.0).floor() as i32;
            let max_x = (center + radius + 1.0).ceil() as i32;
            let min_y = (center - radius - 1.0).floor() as i32;
            let max_y = (center + radius + 1.0).ceil() as i32;
            let origin = center - radius;
            for y in min_y..=max_y {
                for x in min_x..=max_x {
                    let dx = x as f32 + 0.5 - center;
                    let dy = y as f32 + 0.5 - center;
                    let distance = (dx * dx + dy * dy).sqrt();
                    let mask = (radius + 0.5 - distance).clamp(0.0, 1.0);
                    if mask <= 0.0 {
                        continue;
                    }
                    // 图标坐标：与球的包围盒对齐，最近邻采样（已按直径缩放）
                    let u = (x as f32 + 0.5 - origin) / diameter;
                    let v = (y as f32 + 0.5 - origin) / diameter;
                    if !(0.0..1.0).contains(&u) || !(0.0..1.0).contains(&v) {
                        continue;
                    }
                    let ix = (u * icon.side as f32) as u32;
                    let iy = (v * icon.side as f32) as u32;
                    let color = Premul::from_rgba(icon.pixel(ix, iy), alpha * mask);
                    canvas.put(x, y, color);
                }
            }
        }
        None => {
            let base = theme::ACCENT;
            canvas.disc(
                center,
                center,
                radius,
                Premul::new((base.r(), base.g(), base.b()), alpha),
            );
            canvas.ring(
                center,
                center,
                radius - 1.5,
                1.5,
                Premul::white(alpha * 0.75),
            );
        }
    }

    if hovered {
        canvas.ring(
            center,
            center,
            radius - 0.75,
            1.5,
            Premul::white(alpha * 0.38),
        );
    }
}

/// 工具图标：圆形底板 + 白色矢量图标，`progress` 同时控制淡入。
fn paint_tool(
    canvas: &mut Canvas,
    center: (f32, f32),
    diameter: f32,
    tool: Tool,
    hovered: bool,
    progress: f32,
) {
    let radius = diameter * 0.5;
    if radius < 1.0 {
        return;
    }
    let alpha = progress.clamp(0.0, 1.0);
    let base = tool.color();
    // 悬停时底板保持原色，未悬停时压暗一档，形成明暗对比
    let fill = if hovered {
        base
    } else {
        (
            (f32::from(base.0) * 0.82) as u8,
            (f32::from(base.1) * 0.82) as u8,
            (f32::from(base.2) * 0.82) as u8,
        )
    };

    canvas.disc(center.0, center.1, radius, Premul::new(fill, alpha));
    canvas.ring(
        center.0,
        center.1,
        radius - 0.75,
        if hovered { 1.5 } else { 1.0 },
        Premul::white(alpha * if hovered { 1.0 } else { 0.33 }),
    );

    // 白色矢量图标：按 24×24 设计网格映射，占按钮直径的 46%
    let icon_side = diameter * 0.46;
    let scale = icon_side / 24.0;
    let origin = (center.0 - icon_side * 0.5, center.1 - icon_side * 0.5);
    let at = move |x: f32, y: f32| (origin.0 + x * scale, origin.1 + y * scale);
    let line = (1.8 * scale).max(0.9);
    let white = Premul::white(alpha);

    match tool {
        // 班级抽取：一大一小两个人形
        Tool::Picker => {
            let head = at(9.2, 8.2);
            canvas.ring(head.0, head.1, 3.2 * scale, line, white);
            let shoulders = [
                at(3.6, 20.4),
                at(3.6, 17.2),
                at(5.2, 14.8),
                at(9.2, 13.8),
                at(13.2, 14.8),
                at(14.8, 17.2),
                at(14.8, 20.4),
            ];
            canvas.polyline(&shoulders, line, white);
            let second = at(17.2, 9.4);
            canvas.ring(second.0, second.1, 2.4 * scale, line, white);
            let arm = [
                at(16.4, 13.8),
                at(19.6, 14.6),
                at(20.8, 16.8),
                at(20.8, 20.4),
            ];
            canvas.polyline(&arm, line, white);
        }
        // 黑板：矩形边框 + 两道粉笔线
        Tool::Blackboard => {
            canvas.rect_stroke(at(3.0, 4.0), at(21.0, 17.5), line, white);
            canvas.segment(at(6.5, 8.5), at(15.5, 8.5), line, white);
            canvas.segment(at(6.5, 12.0), at(12.5, 12.0), line, white);
        }
    }
}

/// 模块侧的悬浮球组件：负责同步配置、转发事件与生命周期。
#[derive(Default)]
pub struct BallWindow {
    /// 原生分层窗口（创建失败时为 `None`）。
    native: Option<NativeWindow>,
    /// 窗口创建是否已失败（失败后本会话不再重试，只记录日志）。
    failed: bool,
}

impl BallWindow {
    /// 复位交互状态并销毁窗口（模块启动/停止时调用）。
    pub fn reset(&mut self) {
        self.native = None;
        self.failed = false;
    }

    /// 隐藏悬浮球（黑板打开或模块停用时调用），同时立即收起。
    pub fn suspend(&mut self) {
        if let Some(native) = &self.native {
            native.hide();
        }
    }

    /// 收起悬浮球（打开工具后调用）。
    pub fn collapse(&mut self, animated: bool) {
        if let Some(native) = &self.native {
            native.collapse(animated);
        }
    }

    /// 每帧同步配置并取走一个事件。
    pub fn sync(&mut self, ctx: &Context, cfg: &BallConfig, tools: &[Tool]) -> Option<BallEvent> {
        let ppp = ctx.pixels_per_point().max(0.5);
        let geometry = geometry(cfg.size);
        let work = work_area_points(ppp);
        let collapsed = collapsed_position(cfg, geometry, work);

        if self.native.is_none() && !self.failed {
            match NativeWindow::create() {
                Some(native) => {
                    log::info!(
                        "悬浮球已切换到原生分层窗口：直径 {:.0}，展开 {:.0}",
                        geometry.ball,
                        geometry.expanded
                    );
                    self.native = Some(native);
                }
                None => {
                    self.failed = true;
                    log::warn!("悬浮球分层窗口创建失败，本次运行不再显示悬浮球");
                }
            }
        }
        let Some(native) = &self.native else {
            return None;
        };

        native.sync(&BallFrameSpec {
            size: cfg.size,
            ppp,
            opacity: cfg.opacity,
            animate: cfg.animation,
            tools,
            collapsed,
            visible: true,
        });
        native.drain().into_iter().next()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 位置比较（浮点误差容差）。
    fn assert_pos(actual: Pos2, expected: Pos2) {
        assert!(
            (actual.x - expected.x).abs() < 0.01 && (actual.y - expected.y).abs() < 0.01,
            "位置 {actual:?} 与期望 {expected:?} 不一致"
        );
    }

    /// 偏移比较（浮点误差容差）。
    fn assert_vec(actual: Vec2, expected: Vec2) {
        assert!(
            (actual.x - expected.x).abs() < 0.01 && (actual.y - expected.y).abs() < 0.01,
            "偏移 {actual:?} 与期望 {expected:?} 不一致"
        );
    }

    fn area() -> Rect {
        Rect::from_min_max(pos2(0.0, 0.0), pos2(1920.0, 1080.0))
    }

    /// 渲染一帧（ppp = 1，便于按像素断言）。
    fn render(size: f32, progress: f32, tools: &[Tool], hover: Hit) -> Frame {
        let icon = load_icon((geometry(size).ball).round() as u32);
        render_frame(&RenderInput {
            geometry: geometry(size),
            ppp: 1.0,
            progress,
            opacity: 0.9,
            tools,
            hover,
            icon: icon.as_ref(),
        })
    }

    #[test]
    fn ring_offsets_start_at_twelve_and_go_clockwise() {
        assert!(ring_offsets(0, 88.0).is_empty());
        assert_vec(ring_offsets(1, 100.0)[0], Vec2::new(0.0, -100.0));

        // n = 2：12 点与 6 点
        let two = ring_offsets(2, 100.0);
        assert_vec(two[0], Vec2::new(0.0, -100.0));
        assert_vec(two[1], Vec2::new(0.0, 100.0));

        // n = 4：12 点 → 3 点 → 6 点 → 9 点（顺时针）
        let four = ring_offsets(4, 100.0);
        assert_vec(four[0], Vec2::new(0.0, -100.0));
        assert_vec(four[1], Vec2::new(100.0, 0.0));
        assert_vec(four[2], Vec2::new(0.0, 100.0));
        assert_vec(four[3], Vec2::new(-100.0, 0.0));

        // 所有偏移到圆心的距离都等于半径
        for offset in ring_offsets(5, 88.0) {
            assert!((offset.length() - 88.0).abs() < 0.01);
        }
    }

    #[test]
    fn geometry_scales_with_ball_size() {
        let base = geometry(64.0);
        assert_eq!(base.ball, 64.0);
        assert_eq!(base.expanded, 248.0);
        assert_eq!(base.ring, 88.0);
        assert_eq!(base.tool, 48.0);

        let large = geometry(128.0);
        assert_eq!(large.ball, 128.0);
        assert_eq!(large.expanded, 496.0);
        assert_eq!(large.ring, 176.0);
        assert_eq!(large.tool, 96.0);

        // 工具图标不越出展开窗口
        assert!(large.ring + large.tool * 0.5 <= large.expanded * 0.5);
        assert!(base.ring + base.tool * 0.5 <= base.expanded * 0.5);

        // 超范围直径被夹回 40–128
        assert_eq!(geometry(10.0).ball, 40.0);
        assert_eq!(geometry(400.0).ball, 128.0);
    }

    #[test]
    fn canvas_side_grows_when_expanding() {
        let geom = geometry(64.0);
        assert_eq!(canvas_side(geom, 1.0, 0.0), 64);
        assert_eq!(canvas_side(geom, 1.0, 0.3), 248);
        assert_eq!(canvas_side(geom, 1.5, 0.0), 96);
        // 高 DPI 下展开尺寸同样按比例放大
        assert_eq!(canvas_side(geom, 1.5, 1.0), 372);
    }

    #[test]
    fn window_origin_keeps_ball_center() {
        let geom = geometry(64.0);
        let collapsed = pos2(100.0, 200.0);
        // 收起时窗口左上角就是配置位置
        assert_eq!(window_origin(geom, 1.0, 0.0, collapsed), (100, 200));
        // 展开时球心不动：窗口左上角反向偏移 (248 - 64) / 2
        assert_eq!(window_origin(geom, 1.0, 1.0, collapsed), (8, 108));
        // 直径放大到 128 后展开偏移量同样翻倍
        let large = geometry(128.0);
        assert_eq!(window_origin(large, 1.0, 1.0, collapsed), (-84, 16));
    }

    #[test]
    fn render_frame_leaves_gaps_transparent() {
        let frame = render(64.0, 1.0, &[Tool::Picker, Tool::Blackboard], Hit::None);
        assert_eq!(frame.side, 248);
        // 四角必须是全透明（黑底回归的判定点）
        for (x, y) in [(0, 0), (247, 0), (0, 247), (247, 247)] {
            assert_eq!(frame.alpha_at(x, y), 0, "({x}, {y}) 应在圆外且全透明");
        }
        // 球心与两个工具中心都必须可见
        assert!(frame.alpha_at(124, 124) > 200, "球心应不透明");
        assert!(frame.alpha_at(124, 36) > 200, "12 点方向的工具图标应可见");
        assert!(frame.alpha_at(124, 212) > 200, "6 点方向的工具图标应可见");
        // 球体与工具之间的空隙（半径 44 处，既不在球内也不在图标内）保持透明
        for (x, y) in [(124, 80), (124, 168), (80, 124), (168, 124)] {
            assert_eq!(frame.alpha_at(x, y), 0, "({x}, {y}) 位于图标与球体之间");
        }
    }

    #[test]
    fn render_frame_without_icon_still_has_content() {
        let frame = render_frame(&RenderInput {
            geometry: geometry(64.0),
            ppp: 1.0,
            progress: 0.0,
            opacity: 0.9,
            tools: &[],
            hover: Hit::Ball,
            icon: None,
        });
        assert_eq!(frame.side, 64);
        assert_eq!(frame.alpha_at(0, 0), 0);
        assert!(frame.alpha_at(32, 32) > 0);
    }

    #[test]
    fn render_frame_is_premultiplied() {
        let frame = render(64.0, 1.0, &[Tool::Picker], Hit::None);
        let center = frame.premultiplied(124, 124);
        // 预乘约束：任一颜色分量不得大于 alpha
        for channel in &center[..3] {
            assert!(*channel <= center[3], "BGRA 必须是预乘 alpha：{center:?}");
        }
    }

    #[test]
    fn tool_disc_keeps_its_color_order() {
        let frame = render(64.0, 1.0, &[Tool::Picker], Hit::None);
        // 12 点方向工具底板在图标之外的一圈像素：强调色偏蓝，蓝色分量必须最大
        let pixel = frame.premultiplied(124, 20);
        assert!(pixel[3] > 0, "工具底板应不透明：{pixel:?}");
        assert!(
            pixel[0] > pixel[2],
            "BGRA 顺序下蓝色分量应在最低字节：{pixel:?}"
        );
    }

    #[test]
    fn hit_test_distinguishes_ball_tool_and_blank() {
        let geometry = geometry(64.0);
        let tools = [Tool::Picker, Tool::Blackboard];
        // 完全展开：12 点方向的工具、球心、空白
        assert_eq!(
            hit_test(geometry, 1.0, 1.0, &tools, (124.0, 36.0)),
            Hit::Tool(0)
        );
        assert_eq!(
            hit_test(geometry, 1.0, 1.0, &tools, (124.0, 212.0)),
            Hit::Tool(1)
        );
        assert_eq!(
            hit_test(geometry, 1.0, 1.0, &tools, (124.0, 124.0)),
            Hit::Ball
        );
        assert_eq!(hit_test(geometry, 1.0, 1.0, &tools, (5.0, 5.0)), Hit::None);
        // 收起状态只有球体可命中，工具位置不再可点
        assert_eq!(
            hit_test(geometry, 1.0, 0.0, &tools, (32.0, 32.0)),
            Hit::Ball
        );
        assert_eq!(
            hit_test(geometry, 1.0, 0.3, &tools, (124.0, 36.0)),
            Hit::None,
            "进度不足 0.6 时工具不可点击"
        );
    }

    #[test]
    fn clamp_ball_position_keeps_ball_inside_work_area() {
        let size = Vec2::splat(COLLAPSED_SIZE);
        assert_pos(
            clamp_ball_position(pos2(-40.0, -40.0), size, area()),
            pos2(0.0, 0.0),
        );
        assert_pos(
            clamp_ball_position(pos2(5000.0, 5000.0), size, area()),
            pos2(1920.0 - COLLAPSED_SIZE, 1080.0 - COLLAPSED_SIZE),
        );
        assert_pos(
            clamp_ball_position(pos2(100.0, 200.0), size, area()),
            pos2(100.0, 200.0),
        );
    }

    #[test]
    fn expanded_position_preserves_ball_center() {
        let collapsed = pos2(1832.0, 508.0);
        let collapsed_size = Vec2::splat(COLLAPSED_SIZE);
        let expanded_size = Vec2::splat(EXPANDED_SIZE);
        let expanded = expanded_position(collapsed, collapsed_size, expanded_size);

        let before = collapsed + collapsed_size * 0.5;
        let after = expanded + expanded_size * 0.5;
        assert_pos(before, after);
        assert_pos(expanded, pos2(1832.0 - 92.0, 508.0 - 92.0));

        // 尺寸不变时位置也不变
        assert_pos(
            expanded_position(collapsed, collapsed_size, collapsed_size),
            collapsed,
        );
    }

    #[test]
    fn default_position_is_bottom_right() {
        assert_pos(
            default_position(area(), 64.0),
            pos2(1920.0 - 64.0 - 24.0, 1080.0 - 64.0 - 24.0),
        );
        // 直径变大后右/下边缘间距仍为 24
        assert_pos(
            default_position(area(), 128.0),
            pos2(1920.0 - 128.0 - 24.0, 1080.0 - 128.0 - 24.0),
        );
    }

    #[test]
    fn physical_and_logical_coordinates_round_trip() {
        let pos = pos2(100.0, 50.0);
        let physical = points_to_physical(pos, 1.5);
        assert_eq!(physical, (150, 75));
        assert_pos(
            physical_to_points(physical.0 as f32, physical.1 as f32, 1.5),
            pos,
        );
        // 非整数缩放同样可往返（取能被 1.25 整除的坐标）
        let physical = points_to_physical(pos2(33.6, 12.0), 1.25);
        assert_eq!(physical, (42, 15));
        assert_pos(
            physical_to_points(physical.0 as f32, physical.1 as f32, 1.25),
            pos2(33.6, 12.0),
        );
        // 直接换算可保留小数
        assert_pos(physical_to_points(150.0, 75.0, 1.5), pos2(100.0, 50.0));
    }

    #[test]
    fn collapsed_position_falls_back_to_default() {
        let geom = geometry(64.0);
        let cfg = BallConfig::default();
        assert_pos(
            collapsed_position(&cfg, geom, area()),
            default_position(area(), 64.0),
        );

        let cfg = BallConfig {
            x: Some(-100.0),
            y: Some(-100.0),
            ..BallConfig::default()
        };
        assert_pos(collapsed_position(&cfg, geom, area()), pos2(0.0, 0.0));
    }
}
