//! 黑板画板数据模型：笔迹、页面、橡皮几何擦除、选择与视图平移。
//!
//! 全部为纯逻辑（不依赖窗口与输入），便于单元测试：
//! - 坐标统一使用“画板坐标”，与屏幕坐标只差当前页的视图平移量 `pan`；
//!   漫游只改 `pan`，不修改笔迹点坐标；
//! - 橡皮按几何方式擦除：把受影响笔迹切分成不含擦除区域的多段
//!   （保留长度 >= 2 的段），而不是用背景色覆盖；
//! - 选择框命中规则：任一点落在框内，或笔迹包围盒与框相交；
//! - 页面各自保存笔迹与 `pan`，切换页面互不影响。

use egui::{Color32, Pos2, Rect, Vec2};

/// 橡皮半径下限，避免半径为 0 时无法擦除。
const MIN_ERASER_RADIUS: f32 = 0.5;
/// 橡皮路径插值步长相对半径的比例（越小越密）。
const ERASER_STEP_RATIO: f32 = 0.5;

/// 单条笔迹。
#[derive(Clone, Debug, PartialEq)]
pub struct Stroke {
    /// 采样点（画板坐标）。
    pub points: Vec<Pos2>,
    /// 颜色。
    pub color: Color32,
    /// 线宽（逻辑像素）。
    pub width: f32,
}

impl Stroke {
    /// 创建笔迹。
    pub fn new(points: Vec<Pos2>, color: Color32, width: f32) -> Self {
        Self {
            points,
            color,
            width,
        }
    }

    /// 是否被选择框命中：任一点落在框内，或包围盒与框相交。
    pub fn hit_by(&self, rect: Rect) -> bool {
        if self.points.iter().any(|point| rect.contains(*point)) {
            return true;
        }
        self.bounds().intersects(rect)
    }

    /// 点集包围盒（按线宽外扩）；空笔迹返回 [`Rect::NOTHING`]。
    pub fn bounds(&self) -> Rect {
        let mut bounds = Rect::NOTHING;
        for point in &self.points {
            bounds.extend_with(*point);
        }
        if self.points.is_empty() {
            return bounds;
        }
        bounds.expand(self.width.max(0.0) * 0.5)
    }
}

/// 一页：笔迹 + 该页独立的视图平移。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    /// 本页全部笔迹（按绘制顺序）。
    pub strokes: Vec<Stroke>,
    /// 视图平移量（漫游只改这里）。
    pub pan: Vec2,
}

impl Page {
    /// 用橡皮路径擦除本页笔迹，返回被修改（含整条被擦除）的笔迹数量。
    ///
    /// `path` 为橡皮中心经过的点（画板坐标），`radius` 为橡皮半径；
    /// 受影响的笔迹会被切分为若干段，只保留点数 >= 2 的段。
    pub fn erase(&mut self, path: &[Pos2], radius: f32) -> usize {
        if path.is_empty() || self.strokes.is_empty() {
            return 0;
        }
        let radius = radius.max(MIN_ERASER_RADIUS);
        let dots = sample_dots(path, radius * ERASER_STEP_RATIO);
        let mut modified = 0usize;
        let mut kept: Vec<Stroke> = Vec::with_capacity(self.strokes.len());

        for stroke in std::mem::take(&mut self.strokes) {
            let pieces = split_points(&stroke.points, &dots, radius);
            if pieces.is_empty() {
                // 单点笔迹不参与切分：只有被擦到才移除
                if stroke.points.len() == 1 && !erased(stroke.points[0], &dots, radius) {
                    kept.push(stroke);
                } else {
                    modified += 1;
                }
                continue;
            }
            if pieces.len() > 1 || pieces[0].len() != stroke.points.len() {
                modified += 1;
            }
            for points in pieces {
                kept.push(Stroke {
                    points,
                    color: stroke.color,
                    width: stroke.width,
                });
            }
        }

        self.strokes = kept;
        modified
    }
}

/// 黑板：多页 + 当前页 + 选择状态。
#[derive(Clone, Debug, PartialEq)]
pub struct Board {
    /// 全部页面，始终至少保留一页。
    pages: Vec<Page>,
    /// 当前页下标（0 基）。
    current: usize,
    /// 当前选择框（画板坐标）。
    selection: Option<Rect>,
    /// 当前页被选中的笔迹下标。
    selected: Vec<usize>,
}

impl Default for Board {
    fn default() -> Self {
        Self::new()
    }
}

impl Board {
    /// 创建只有一页空白页的黑板。
    pub fn new() -> Self {
        Self {
            pages: vec![Page::default()],
            current: 0,
            selection: None,
            selected: Vec::new(),
        }
    }

    /// 用外部页面重建画板（导入笔记）：至少保留一页，当前页夹紧到合法范围并清除选择。
    pub fn from_pages(pages: Vec<Page>, current: usize) -> Self {
        let pages = if pages.is_empty() {
            vec![Page::default()]
        } else {
            pages
        };
        let current = current.min(pages.len() - 1);
        Self {
            pages,
            current,
            selection: None,
            selected: Vec::new(),
        }
    }

    /// 全部页面（按顺序）。
    pub fn pages(&self) -> &[Page] {
        &self.pages
    }

    /// 是否已有任何笔迹（任意一页非空），用于导入前判断是否需要覆盖确认。
    pub fn has_ink(&self) -> bool {
        self.pages.iter().any(|page| !page.strokes.is_empty())
    }

    /// 在当前页追加笔迹；点集为空时忽略并返回 `None`。
    pub fn add_stroke(&mut self, stroke: Stroke) -> Option<usize> {
        if stroke.points.is_empty() {
            return None;
        }
        let page = self.pages.get_mut(self.current)?;
        page.strokes.push(stroke);
        Some(page.strokes.len() - 1)
    }

    /// 页面总数。
    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    /// 当前页下标（0 基）。
    pub fn current_index(&self) -> usize {
        self.current
    }

    /// 页码文本，形如 `2 / 3`。
    pub fn page_label(&self) -> String {
        format!("{} / {}", self.current + 1, self.pages.len())
    }

    /// 当前页（只读）。
    pub fn page(&self) -> &Page {
        &self.pages[self.current]
    }

    /// 当前页（可写）。
    pub fn page_mut(&mut self) -> &mut Page {
        &mut self.pages[self.current]
    }

    /// 在末尾新建空白页并切换过去，返回新页下标。
    pub fn new_page(&mut self) -> usize {
        self.pages.push(Page::default());
        self.current = self.pages.len() - 1;
        self.clear_selection();
        self.current
    }

    /// 上一页；已在第一页时返回 `false`。
    pub fn prev_page(&mut self) -> bool {
        if self.current == 0 {
            return false;
        }
        self.current -= 1;
        self.clear_selection();
        true
    }

    /// 下一页；已在最后一页时返回 `false`。
    pub fn next_page(&mut self) -> bool {
        if self.current + 1 >= self.pages.len() {
            return false;
        }
        self.current += 1;
        self.clear_selection();
        true
    }

    /// 当前页视图平移量。
    pub fn pan(&self) -> Vec2 {
        self.page().pan
    }

    /// 平移当前页视图（不修改笔迹坐标）。
    pub fn pan_by(&mut self, delta: Vec2) {
        self.page_mut().pan += delta;
    }

    /// 以点为圆心擦除当前页笔迹，返回被修改的笔迹数量。
    pub fn erase_at(&mut self, point: Pos2, radius: f32) -> usize {
        self.erase_path(&[point], radius)
    }

    /// 沿路径擦除当前页笔迹，返回被修改的笔迹数量。
    pub fn erase_path(&mut self, path: &[Pos2], radius: f32) -> usize {
        self.page_mut().erase(path, radius)
    }

    /// 框选当前页笔迹，返回命中数量。
    pub fn rect_select(&mut self, rect: Rect) -> usize {
        let hits: Vec<usize> = self
            .page()
            .strokes
            .iter()
            .enumerate()
            .filter(|(_, stroke)| stroke.hit_by(rect))
            .map(|(index, _)| index)
            .collect();
        self.selection = Some(rect);
        self.selected = hits;
        self.selected.len()
    }

    /// 当前选择框。
    pub fn selection(&self) -> Option<Rect> {
        self.selection
    }

    /// 当前页被选中的笔迹下标。
    pub fn selected(&self) -> &[usize] {
        &self.selected
    }

    /// 整体平移选中的笔迹（选择框同步移动）。
    pub fn move_selected(&mut self, delta: Vec2) {
        if self.selected.is_empty() || delta == Vec2::ZERO {
            return;
        }
        let selected = self.selected.clone();
        let page = self.pages.get_mut(self.current);
        let Some(page) = page else {
            return;
        };
        for index in selected {
            if let Some(stroke) = page.strokes.get_mut(index) {
                for point in &mut stroke.points {
                    *point += delta;
                }
            }
        }
        if let Some(rect) = self.selection {
            self.selection = Some(rect.translate(delta));
        }
    }

    /// 清除选择（工具栏切换或点击空白处）。
    pub fn clear_selection(&mut self) {
        self.selection = None;
        self.selected.clear();
    }

    /// 清空当前页的全部笔迹与选择，返回被清掉的笔迹数量。
    ///
    /// 只影响当前页：页结构与总数不变，页码保持，其他页的笔迹与平移量不受影响。
    pub fn clear_current_page(&mut self) -> usize {
        let Some(page) = self.pages.get_mut(self.current) else {
            return 0;
        };
        let cleared = page.strokes.len();
        page.strokes.clear();
        self.clear_selection();
        cleared
    }
}

/// 判断点是否落在任一橡皮采样点的半径内。
fn erased(point: Pos2, dots: &[Pos2], radius: f32) -> bool {
    dots.iter().any(|dot| dot.distance(point) <= radius)
}

/// 把一条笔迹的点列按“是否被擦除”切分为若干段，只保留点数 >= 2 的段。
fn split_points(points: &[Pos2], dots: &[Pos2], radius: f32) -> Vec<Vec<Pos2>> {
    let mut pieces: Vec<Vec<Pos2>> = Vec::new();
    let mut current: Vec<Pos2> = Vec::new();
    for point in points {
        if dots.iter().any(|dot| dot.distance(*point) <= radius) {
            if current.len() >= 2 {
                pieces.push(std::mem::take(&mut current));
            } else {
                current.clear();
            }
        } else {
            current.push(*point);
        }
    }
    if current.len() >= 2 {
        pieces.push(current);
    }
    pieces
}

/// 把路径按固定步长插值为橡皮采样点，避免快速划过时留下空隙。
fn sample_dots(path: &[Pos2], step: f32) -> Vec<Pos2> {
    match path.len() {
        0 => Vec::new(),
        1 => vec![path[0]],
        _ => {
            let step = step.max(MIN_ERASER_RADIUS);
            let mut dots = vec![path[0]];
            for pair in path.windows(2) {
                let (from, to) = (pair[0], pair[1]);
                let distance = from.distance(to);
                if distance <= f32::EPSILON {
                    continue;
                }
                let count = (distance / step).ceil() as usize;
                for index in 1..=count {
                    let ratio = index as f32 / count as f32;
                    dots.push(from + (to - from) * ratio);
                }
            }
            dots
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::pos2;

    fn white() -> Color32 {
        Color32::WHITE
    }

    /// 水平笔迹：(0,0) … (100,0)，每个整数点一个采样。
    fn horizontal(len: usize) -> Stroke {
        Stroke::new(
            (0..len).map(|x| pos2(x as f32, 0.0)).collect(),
            white(),
            4.0,
        )
    }

    fn board_with(strokes: Vec<Stroke>) -> Board {
        let mut board = Board::new();
        for stroke in strokes {
            board.add_stroke(stroke);
        }
        board
    }

    #[test]
    fn erase_in_middle_splits_stroke() {
        let mut board = board_with(vec![horizontal(101)]);
        assert_eq!(board.erase_at(pos2(50.0, 0.0), 5.0), 1);

        let page = board.page();
        assert_eq!(page.strokes.len(), 2, "中间擦断应切成两段");
        let first = &page.strokes[0].points;
        let second = &page.strokes[1].points;
        assert_eq!(first.first(), Some(&pos2(0.0, 0.0)));
        assert_eq!(first.last(), Some(&pos2(44.0, 0.0)));
        assert_eq!(second.first(), Some(&pos2(56.0, 0.0)));
        assert_eq!(second.last(), Some(&pos2(100.0, 0.0)));
        // 颜色与线宽保持不变
        assert_eq!(page.strokes[0].color, white());
        assert_eq!(page.strokes[0].width, 4.0);
    }

    #[test]
    fn erase_at_end_trims_stroke() {
        let mut board = board_with(vec![horizontal(101)]);
        assert_eq!(board.erase_at(pos2(100.0, 0.0), 5.0), 1);

        let page = board.page();
        assert_eq!(page.strokes.len(), 1);
        let points = &page.strokes[0].points;
        assert_eq!(points.first(), Some(&pos2(0.0, 0.0)));
        assert_eq!(points.last(), Some(&pos2(94.0, 0.0)));
        assert_eq!(points.len(), 95);
    }

    #[test]
    fn erase_whole_stroke_removes_it() {
        let mut board = board_with(vec![horizontal(101)]);
        assert_eq!(board.erase_at(pos2(50.0, 0.0), 200.0), 1);
        assert!(board.page().strokes.is_empty(), "整条笔迹应被移除");
    }

    #[test]
    fn erase_path_covers_gaps_between_points() {
        let mut board = board_with(vec![horizontal(101)]);
        // 两点相距很远，插值后仍应连续擦除
        let modified = board.erase_path(&[pos2(25.0, 0.0), pos2(75.0, 0.0)], 3.0);
        assert_eq!(modified, 1);

        let page = board.page();
        assert_eq!(page.strokes.len(), 2);
        assert!(page.strokes[0].points.iter().all(|p| p.x < 25.0));
        assert!(page.strokes[1].points.iter().all(|p| p.x > 75.0));
    }

    #[test]
    fn erase_misses_unaffected_strokes() {
        let far = Stroke::new(vec![pos2(0.0, 500.0), pos2(100.0, 500.0)], white(), 4.0);
        let mut board = board_with(vec![far.clone()]);
        assert_eq!(board.erase_at(pos2(50.0, 0.0), 10.0), 0);
        assert_eq!(board.page().strokes, vec![far]);
    }

    #[test]
    fn erase_keeps_single_point_stroke_unless_hit() {
        let dot = Stroke::new(vec![pos2(10.0, 10.0)], white(), 4.0);
        let mut board = board_with(vec![dot.clone()]);
        assert_eq!(board.erase_at(pos2(90.0, 90.0), 4.0), 0);
        assert_eq!(board.page().strokes, vec![dot]);

        assert_eq!(board.erase_at(pos2(10.0, 10.0), 4.0), 1);
        assert!(board.page().strokes.is_empty());
    }

    #[test]
    fn rect_select_hits_points_and_bounds() {
        let horizontal_line = Stroke::new(vec![pos2(0.0, 0.0), pos2(100.0, 0.0)], white(), 4.0);
        let diagonal = Stroke::new(vec![pos2(200.0, 200.0), pos2(300.0, 300.0)], white(), 4.0);
        let mut board = board_with(vec![horizontal_line, diagonal]);

        // 命中水平线：有点落在框内
        let rect = Rect::from_min_max(pos2(40.0, -5.0), pos2(60.0, 5.0));
        assert_eq!(board.rect_select(rect), 1);
        assert_eq!(board.selected(), &[0]);
        assert_eq!(board.selection(), Some(rect));

        // 命中对角线：包围盒与框相交（框内没有原始采样点）
        let rect = Rect::from_min_max(pos2(290.0, 200.0), pos2(310.0, 210.0));
        assert_eq!(board.rect_select(rect), 1);
        assert_eq!(board.selected(), &[1]);

        // 空白区域不命中
        let rect = Rect::from_min_max(pos2(500.0, 500.0), pos2(520.0, 520.0));
        assert_eq!(board.rect_select(rect), 0);
        assert!(board.selected().is_empty());
    }

    #[test]
    fn move_selected_shifts_points_and_selection() {
        let mut board = board_with(vec![
            Stroke::new(vec![pos2(0.0, 0.0), pos2(10.0, 0.0)], white(), 4.0),
            Stroke::new(vec![pos2(100.0, 100.0), pos2(110.0, 100.0)], white(), 4.0),
        ]);
        let rect = Rect::from_min_max(pos2(-5.0, -5.0), pos2(20.0, 20.0));
        assert_eq!(board.rect_select(rect), 1);

        board.move_selected(Vec2::new(30.0, 40.0));
        assert_eq!(
            board.page().strokes[0].points,
            vec![pos2(30.0, 40.0), pos2(40.0, 40.0)],
            "选中笔迹整体平移"
        );
        assert_eq!(
            board.page().strokes[1].points,
            vec![pos2(100.0, 100.0), pos2(110.0, 100.0)],
            "未选中笔迹不动"
        );
        assert_eq!(
            board.selection(),
            Some(Rect::from_min_max(pos2(25.0, 35.0), pos2(50.0, 60.0)))
        );

        board.clear_selection();
        assert!(board.selected().is_empty());
        assert_eq!(board.selection(), None);
    }

    #[test]
    fn pages_are_independent_and_boundaries_disabled() {
        let mut board = Board::new();
        assert_eq!(board.page_count(), 1);
        assert_eq!(board.page_label(), "1 / 1");
        assert!(!board.prev_page(), "第一页不能再往前");
        assert!(!board.next_page(), "单页时下一页禁用");

        board.add_stroke(horizontal(5));
        board.pan_by(Vec2::new(10.0, 20.0));

        assert_eq!(board.new_page(), 1);
        assert_eq!(board.page_count(), 2);
        assert_eq!(board.page_label(), "2 / 2");
        assert_eq!(board.page().strokes.len(), 0, "新页为空");
        assert_eq!(board.pan(), Vec2::ZERO, "新页各自保存平移");

        board.add_stroke(Stroke::new(
            vec![pos2(0.0, 0.0), pos2(1.0, 1.0)],
            white(),
            2.0,
        ));
        assert_eq!(board.page().strokes.len(), 1);

        assert!(board.prev_page());
        assert_eq!(board.page_label(), "1 / 2");
        assert_eq!(board.page().strokes.len(), 1);
        assert_eq!(board.pan(), Vec2::new(10.0, 20.0), "切页保留各自平移");
        assert!(!board.prev_page());
        assert!(board.next_page());
        assert!(!board.next_page(), "最后一页不能再往后");
    }

    #[test]
    fn pan_does_not_modify_points() {
        let mut board = board_with(vec![horizontal(10)]);
        let before = board.page().strokes[0].points.clone();
        board.pan_by(Vec2::new(-40.0, 25.0));
        assert_eq!(board.pan(), Vec2::new(-40.0, 25.0));
        assert_eq!(board.page().strokes[0].points, before);
    }

    #[test]
    fn add_stroke_ignores_empty_points() {
        let mut board = Board::new();
        assert_eq!(
            board.add_stroke(Stroke::new(Vec::new(), white(), 4.0)),
            None
        );
        assert_eq!(board.page().strokes.len(), 0);
    }

    #[test]
    fn page_switch_clears_selection() {
        let mut board = board_with(vec![horizontal(10)]);
        board.rect_select(Rect::from_min_max(pos2(-1.0, -1.0), pos2(20.0, 20.0)));
        assert_eq!(board.selected().len(), 1);

        board.new_page();
        assert!(board.selected().is_empty());
        assert_eq!(board.selection(), None);
    }

    #[test]
    fn clear_current_page_only_affects_current_page() {
        let mut board = board_with(vec![horizontal(10)]);
        board.pan_by(Vec2::new(12.0, -8.0));
        board.new_page();
        board.add_stroke(Stroke::new(
            vec![pos2(5.0, 5.0), pos2(6.0, 6.0)],
            white(),
            2.0,
        ));
        assert_eq!(board.page_label(), "2 / 2");

        // 回到第一页并选中，清空后选择与笔迹都消失
        assert!(board.prev_page());
        board.rect_select(Rect::from_min_max(pos2(-1.0, -1.0), pos2(20.0, 20.0)));
        assert_eq!(board.selected().len(), 1);

        assert_eq!(board.clear_current_page(), 1);
        assert!(board.page().strokes.is_empty());
        assert!(board.selected().is_empty());
        assert_eq!(board.selection(), None);
        assert_eq!(board.page_count(), 2, "页结构不变");
        assert_eq!(board.page_label(), "1 / 2", "页码不变");
        assert_eq!(board.pan(), Vec2::new(12.0, -8.0), "当前页平移保留");

        // 其他页不受影响
        assert!(board.next_page());
        assert_eq!(board.page().strokes.len(), 1);

        // 空页上重复清空是安全的
        assert!(board.prev_page());
        assert_eq!(board.clear_current_page(), 0);
        assert!(board.page().strokes.is_empty());
    }
}
