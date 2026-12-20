//! 统一矢量图标库：用 `Painter` 的线条、圆与矩形自绘，不依赖图标字体或外部素材。
//!
//! 全部图标都按 24×24 的设计网格描述，再等比映射到调用方给出的矩形，
//! 因此同一份坐标在 14px 的导航行与 28px 的工具钮里观感一致。
//! 线宽由调用方传入（建议 1.5–2），端点统一为圆头，风格与深色主题保持一致。

use egui::{Color32, Pos2, Rect, Shape, Stroke, Vec2, vec2};

/// 图标种类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    /// 倒计时（秒表）。
    Timer,
    /// 一文（文档）。
    Article,
    /// 网络小新闻（报纸）。
    News,
    /// 班级工具 / 班级抽取（人物）。
    People,
    /// 黑板（画板）。
    Blackboard,
    /// 选择工具（箭头指针）。
    Cursor,
    /// 笔迹工具。
    Pen,
    /// 橡皮工具。
    Eraser,
    /// 漫游工具（四向平移）。
    Pan,
    /// 新建页。
    AddPage,
    /// 上一页。
    Prev,
    /// 下一页。
    Next,
    /// 关闭。
    Close,
    /// 最小化。
    Minimize,
    /// 刷新。
    Refresh,
    /// 设置。
    Settings,
    /// 目录。
    Folder,
    /// 链接 / 仓库地址。
    Link,
    /// 退出程序。
    Exit,
    /// 完成 / 已是最新。
    Check,
    /// 清空（垃圾桶）。
    Trash,
    /// 导出（软盘）。
    Save,
    /// 导入（文件夹）。
    Open,
}

/// 设计网格边长。
const GRID: f32 = 24.0;
/// 圆弧采样段数（越大越平滑）。
const ARC_STEPS: usize = 32;

/// 在 `rect` 内绘制 `icon`，线条颜色为 `color`，线宽为 `stroke`（按缩放等比放大）。
pub fn paint(painter: &egui::Painter, rect: Rect, icon: Icon, color: Color32, stroke: f32) {
    let scale = (rect.width().min(rect.height()) / GRID).max(0.01);
    let width = (stroke * scale).max(0.6);
    let line = Stroke::new(width, color);
    // 非正方形区域也把 24×24 网格居中，避免图标被拉伸
    let origin = rect.center() - Vec2::splat(GRID * scale) * 0.5;
    let at = move |x: f32, y: f32| origin + vec2(x * scale, y * scale);
    let pen = Pen {
        painter,
        at: &at,
        line,
        scale,
    };

    match icon {
        Icon::Timer => pen.timer(),
        Icon::Article => pen.article(),
        Icon::News => pen.news(),
        Icon::People => pen.people(),
        Icon::Blackboard => pen.blackboard(),
        Icon::Cursor => pen.cursor(),
        Icon::Pen => pen.pen(),
        Icon::Eraser => pen.eraser(),
        Icon::Pan => pen.pan(),
        Icon::AddPage => pen.add_page(),
        Icon::Prev => pen.prev(),
        Icon::Next => pen.next(),
        Icon::Close => pen.close(),
        Icon::Minimize => pen.minimize(),
        Icon::Refresh => pen.refresh(),
        Icon::Settings => pen.settings(),
        Icon::Folder => pen.folder(),
        Icon::Link => pen.link(),
        Icon::Exit => pen.exit(),
        Icon::Check => pen.check(),
        Icon::Trash => pen.trash(),
        Icon::Save => pen.save(),
        Icon::Open => pen.open(),
    }
}

/// 绘图上下文：把 24×24 网格坐标映射到实际像素。
struct Pen<'a> {
    painter: &'a egui::Painter,
    at: &'a dyn Fn(f32, f32) -> Pos2,
    line: Stroke,
    scale: f32,
}

impl Pen<'_> {
    /// 网格坐标点。
    fn p(&self, x: f32, y: f32) -> Pos2 {
        (self.at)(x, y)
    }

    /// 线段。
    fn seg(&self, from: (f32, f32), to: (f32, f32)) {
        self.painter
            .line_segment([self.p(from.0, from.1), self.p(to.0, to.1)], self.line);
    }

    /// 折线（不闭合）。
    fn polyline(&self, points: &[(f32, f32)]) {
        let points: Vec<Pos2> = points.iter().map(|(x, y)| self.p(*x, *y)).collect();
        self.painter.add(Shape::line(points, self.line));
    }

    /// 闭合轮廓。
    fn closed(&self, points: &[(f32, f32)]) {
        let points: Vec<Pos2> = points.iter().map(|(x, y)| self.p(*x, *y)).collect();
        self.painter.add(Shape::closed_line(points, self.line));
    }

    /// 圆形轮廓。
    fn circle(&self, center: (f32, f32), radius: f32) {
        self.painter
            .circle_stroke(self.p(center.0, center.1), radius * self.scale, self.line);
    }

    /// 实心圆点。
    fn dot(&self, center: (f32, f32), radius: f32) {
        self.painter.circle_filled(
            self.p(center.0, center.1),
            radius * self.scale,
            self.line.color,
        );
    }

    /// 矩形轮廓。
    fn rect(&self, min: (f32, f32), max: (f32, f32), radius: u8) {
        self.painter.rect_stroke(
            Rect::from_min_max(self.p(min.0, min.1), self.p(max.0, max.1)),
            egui::CornerRadius::same(radius),
            self.line,
            egui::StrokeKind::Middle,
        );
    }

    /// 实心矩形。
    fn fill_rect(&self, min: (f32, f32), max: (f32, f32), radius: u8) {
        self.painter.rect_filled(
            Rect::from_min_max(self.p(min.0, min.1), self.p(max.0, max.1)),
            egui::CornerRadius::same(radius),
            self.line.color,
        );
    }

    /// 圆弧（角度使用屏幕坐标：0 指向右侧，正角度向下）。
    fn arc(&self, center: (f32, f32), radius: f32, start: f32, end: f32) {
        let step = (end - start) / ARC_STEPS as f32;
        let points: Vec<Pos2> = (0..=ARC_STEPS)
            .map(|index| {
                let angle = start + step * index as f32;
                self.p(
                    center.0 + angle.cos() * radius,
                    center.1 + angle.sin() * radius,
                )
            })
            .collect();
        self.painter.add(Shape::line(points, self.line));
    }

    /// 箭头头部：`tip` 为尖端，`dir` 为指向方向（网格坐标，无需单位化）。
    fn arrow(&self, tip: (f32, f32), dir: (f32, f32), size: f32) {
        let length = (dir.0 * dir.0 + dir.1 * dir.1).sqrt();
        if length <= f32::EPSILON {
            return;
        }
        let unit = (dir.0 / length, dir.1 / length);
        // 两条边与箭头方向成 ±35°
        let spread = 35f32.to_radians();
        for sign in [1.0_f32, -1.0] {
            let angle = sign * spread;
            let dx = unit.0 * angle.cos() - unit.1 * angle.sin();
            let dy = unit.0 * angle.sin() + unit.1 * angle.cos();
            self.seg(tip, (tip.0 - dx * size, tip.1 - dy * size));
        }
    }

    /// 倒计时：秒表（表冠 + 表盘 + 指针）。
    fn timer(&self) {
        self.circle((12.0, 13.0), 7.5);
        self.seg((10.4, 3.2), (13.6, 3.2));
        self.seg((12.0, 3.2), (12.0, 5.5));
        self.seg((12.0, 13.0), (12.0, 8.8));
        self.seg((12.0, 13.0), (15.4, 13.0));
    }

    /// 一文：文档 + 三行文字。
    fn article(&self) {
        self.rect((5.0, 3.0), (19.0, 21.0), 2);
        self.seg((8.0, 8.0), (16.0, 8.0));
        self.seg((8.0, 11.5), (16.0, 11.5));
        self.seg((8.0, 15.0), (13.0, 15.0));
    }

    /// 网络小新闻：报纸（图片块 + 标题行）。
    fn news(&self) {
        self.rect((3.0, 5.0), (21.0, 19.0), 2);
        self.fill_rect((5.6, 7.6), (10.2, 11.4), 1);
        self.seg((12.2, 8.0), (18.6, 8.0));
        self.seg((12.2, 11.0), (18.6, 11.0));
        self.seg((5.6, 14.0), (18.6, 14.0));
        self.seg((5.6, 16.6), (14.6, 16.6));
    }

    /// 人物：一大一小两个人形（班级工具 / 班级抽取）。
    fn people(&self) {
        // 主人物：头 + 肩
        self.circle((9.2, 8.2), 3.2);
        self.polyline(&[
            (3.6, 20.4),
            (3.6, 17.2),
            (5.2, 14.8),
            (9.2, 13.8),
            (13.2, 14.8),
            (14.8, 17.2),
            (14.8, 20.4),
        ]);
        // 次人物：头 + 右肩
        self.circle((17.2, 9.4), 2.4);
        self.polyline(&[(16.4, 13.8), (19.6, 14.6), (20.8, 16.8), (20.8, 20.4)]);
    }

    /// 黑板：画板 + 支架 + 粉笔线。
    fn blackboard(&self) {
        self.rect((3.0, 4.0), (21.0, 17.5), 2);
        self.seg((7.0, 17.5), (6.0, 21.0));
        self.seg((17.0, 17.5), (18.0, 21.0));
        self.seg((6.5, 8.5), (15.5, 8.5));
        self.seg((6.5, 12.0), (12.5, 12.0));
    }

    /// 选择：鼠标箭头指针。
    fn cursor(&self) {
        self.closed(&[
            (6.4, 3.2),
            (6.4, 18.2),
            (10.0, 14.4),
            (12.4, 20.6),
            (14.8, 19.6),
            (12.4, 13.6),
            (17.4, 13.2),
        ]);
    }

    /// 笔迹：钢笔轮廓 + 笔尖。
    fn pen(&self) {
        self.closed(&[
            (16.6, 3.6),
            (20.4, 7.4),
            (8.8, 19.0),
            (3.6, 20.4),
            (5.0, 15.2),
        ]);
        self.seg((15.2, 5.0), (19.0, 8.8));
    }

    /// 橡皮：斜置的橡皮块 + 分界线。
    fn eraser(&self) {
        self.closed(&[(4.0, 15.0), (13.0, 6.0), (20.0, 13.0), (11.0, 22.0)]);
        self.seg((8.4, 10.6), (15.4, 17.6));
    }

    /// 漫游：四向箭头。
    fn pan(&self) {
        self.seg((12.0, 4.0), (12.0, 20.0));
        self.seg((4.0, 12.0), (20.0, 12.0));
        self.arrow((12.0, 4.0), (0.0, -1.0), 3.2);
        self.arrow((12.0, 20.0), (0.0, 1.0), 3.2);
        self.arrow((4.0, 12.0), (-1.0, 0.0), 3.2);
        self.arrow((20.0, 12.0), (1.0, 0.0), 3.2);
    }

    /// 新建页：空白页 + 加号。
    fn add_page(&self) {
        self.rect((5.5, 3.0), (18.5, 21.0), 2);
        self.seg((12.0, 8.4), (12.0, 16.0));
        self.seg((8.2, 12.2), (15.8, 12.2));
    }

    /// 上一页：左向折角。
    fn prev(&self) {
        self.polyline(&[(15.0, 4.8), (8.2, 12.0), (15.0, 19.2)]);
    }

    /// 下一页：右向折角。
    fn next(&self) {
        self.polyline(&[(9.0, 4.8), (15.8, 12.0), (9.0, 19.2)]);
    }

    /// 关闭：叉号。
    fn close(&self) {
        self.seg((7.5, 7.5), (16.5, 16.5));
        self.seg((16.5, 7.5), (7.5, 16.5));
    }

    /// 最小化：底部横线。
    fn minimize(&self) {
        self.seg((6.0, 16.0), (18.0, 16.0));
    }

    /// 刷新：缺口的圆环 + 箭头。
    fn refresh(&self) {
        let start = -50f32.to_radians();
        let end = 250f32.to_radians();
        self.arc((12.0, 12.0), 7.4, start, end);
        let tip = (12.0 + end.cos() * 7.4, 12.0 + end.sin() * 7.4);
        // 切线方向：角度增加方向
        self.arrow(tip, (-end.sin(), end.cos()), 3.6);
    }

    /// 设置：齿轮（圆环 + 八根短齿）。
    fn settings(&self) {
        self.circle((12.0, 12.0), 3.4);
        for index in 0..8 {
            let angle = (index as f32 * 45.0).to_radians();
            let (sin, cos) = angle.sin_cos();
            self.seg(
                (12.0 + cos * 5.4, 12.0 + sin * 5.4),
                (12.0 + cos * 8.4, 12.0 + sin * 8.4),
            );
        }
    }

    /// 目录：文件夹。
    fn folder(&self) {
        self.closed(&[
            (3.2, 19.6),
            (3.2, 6.2),
            (9.2, 6.2),
            (11.2, 9.2),
            (20.8, 9.2),
            (20.8, 19.6),
        ]);
    }

    /// 链接：两个斜向交错的链环。
    fn link(&self) {
        // 左下链环：缺口朝右上（-45°）
        self.arc((9.6, 14.4), 3.9, 0f32.to_radians(), 270f32.to_radians());
        // 右上链环：缺口朝左下（135°）
        self.arc((14.4, 9.6), 3.9, 225f32.to_radians(), 495f32.to_radians());
    }

    /// 退出：门 + 向外的箭头。
    fn exit(&self) {
        self.polyline(&[(14.0, 3.5), (5.0, 3.5), (5.0, 20.5), (14.0, 20.5)]);
        self.seg((11.0, 12.0), (20.0, 12.0));
        self.arrow((20.0, 12.0), (1.0, 0.0), 3.4);
    }

    /// 完成：对勾。
    fn check(&self) {
        self.polyline(&[(5.0, 12.6), (9.8, 17.4), (19.0, 6.6)]);
    }

    /// 清空：垃圾桶（盖沿 + 提手 + 桶身 + 两道竖线）。
    fn trash(&self) {
        self.seg((4.5, 6.6), (19.5, 6.6));
        self.seg((9.4, 4.0), (14.6, 4.0));
        self.polyline(&[(6.8, 6.6), (7.8, 20.0), (16.2, 20.0), (17.2, 6.6)]);
        self.seg((10.6, 9.8), (10.6, 16.8));
        self.seg((13.4, 9.8), (13.4, 16.8));
    }

    /// 导出：软盘（外框 + 顶部挡板 + 底部标签）。
    fn save(&self) {
        self.closed(&[
            (4.0, 4.0),
            (16.6, 4.0),
            (20.0, 7.4),
            (20.0, 20.0),
            (4.0, 20.0),
        ]);
        self.polyline(&[(7.6, 4.0), (7.6, 9.4), (16.4, 9.4), (16.4, 4.0)]);
        self.polyline(&[(7.6, 20.0), (7.6, 13.4), (16.4, 13.4), (16.4, 20.0)]);
    }

    /// 导入：文件夹（带标签页，开口朝右）。
    fn open(&self) {
        self.closed(&[
            (3.5, 19.5),
            (3.5, 5.5),
            (9.0, 5.5),
            (11.0, 8.2),
            (20.5, 8.2),
            (20.5, 19.5),
        ]);
        self.seg((3.5, 8.2), (11.0, 8.2));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::pos2;

    /// 全部图标都能在无渲染后端的环境下绘制而不 panic。
    #[test]
    fn draws_every_icon_without_panic() {
        let ctx = egui::Context::default();
        let icons = [
            Icon::Timer,
            Icon::Article,
            Icon::News,
            Icon::People,
            Icon::Blackboard,
            Icon::Cursor,
            Icon::Pen,
            Icon::Eraser,
            Icon::Pan,
            Icon::AddPage,
            Icon::Prev,
            Icon::Next,
            Icon::Close,
            Icon::Minimize,
            Icon::Refresh,
            Icon::Settings,
            Icon::Folder,
            Icon::Link,
            Icon::Exit,
            Icon::Check,
            Icon::Trash,
            Icon::Save,
            Icon::Open,
        ];

        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                for (index, icon) in icons.iter().enumerate() {
                    let rect = Rect::from_min_size(
                        pos2(10.0 + index as f32 * 30.0, 10.0),
                        Vec2::splat(24.0),
                    );
                    paint(ui.painter(), rect, *icon, Color32::WHITE, 1.6);
                }
                // 非正方形区域与极小区域同样不应越界绘制或 panic
                paint(
                    ui.painter(),
                    Rect::from_min_size(pos2(0.0, 40.0), vec2(40.0, 16.0)),
                    Icon::Refresh,
                    Color32::WHITE,
                    1.5,
                );
                paint(
                    ui.painter(),
                    Rect::from_min_size(pos2(0.0, 60.0), Vec2::ZERO),
                    Icon::Close,
                    Color32::WHITE,
                    1.5,
                );
            });
        });
    }
}
