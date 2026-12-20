//! 黑板笔记的 JSON 导出与导入。
//!
//! 文件格式固定为（`format` / `version` 必填，其余字段按页保存）：
//!
//! ```json
//! {
//!   "format": "classtools.blackboard",
//!   "version": 1,
//!   "exported_at": "2026-12-21T10:00:00+08:00",
//!   "current": 0,
//!   "pages": [
//!     {
//!       "pan": [0.0, 0.0],
//!       "strokes": [
//!         {
//!           "points": [[10.0, 10.0], [20.0, 20.0]],
//!           "color": [255, 255, 255, 255],
//!           "width": 4.0
//!         }
//!       ]
//!     }
//!   ]
//! }
//! ```
//!
//! 导入时先完整校验（格式 / 版本 / 数量上限 / 坐标 / 线宽 / 颜色），
//! 全部通过后才构造新的 [`Board`] 返回；调用方据此替换画板，校验失败不影响现有笔记。
//! 颜色配置（`blackboard.pen_color` 等）不在文件内，导入不改变 cfg。

use std::path::{Path, PathBuf};

use chrono::{DateTime, Local, SecondsFormat};
use egui::{Color32, Pos2, Vec2, pos2};
use serde::{Deserialize, Serialize};

use super::canvas::{Board, Page, Stroke};

/// 文件格式标识。
const FORMAT: &str = "classtools.blackboard";
/// 当前支持的文件版本。
const VERSION: u32 = 1;
/// 读取文件大小上限（32 MB）。
const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;
/// 页数上限。
const MAX_PAGES: usize = 200;
/// 单页笔迹数上限。
const MAX_STROKES_PER_PAGE: usize = 5000;
/// 单条笔迹采样点上限。
const MAX_POINTS_PER_STROKE: usize = 10_000;
/// 全文件采样点总数上限。
const MAX_TOTAL_POINTS: usize = 500_000;
/// 坐标（含平移量）绝对值上限。
const MAX_COORDINATE: f32 = 1e6;
/// 线宽取值范围。
const WIDTH_RANGE: (f32, f32) = (0.1, 200.0);
/// 导出目录名（`data\blackboard`）。
const EXPORT_DIR: &str = "blackboard";
/// 临时文件后缀，写完后替换目标文件。
const TEMP_SUFFIX: &str = ".tmp";

/// 导出文件根结构。
#[derive(Debug, Serialize, Deserialize)]
struct FileDto {
    /// 固定为 [`FORMAT`]。
    format: String,
    /// 固定为 [`VERSION`]。
    version: u32,
    /// 导出时间（RFC3339）。
    #[serde(default)]
    exported_at: String,
    /// 当前页下标（0 基）。
    #[serde(default)]
    current: usize,
    /// 页面列表（至少一页）。
    pages: Vec<PageDto>,
}

/// 单页。
#[derive(Debug, Serialize, Deserialize)]
struct PageDto {
    /// 视图平移量。
    #[serde(default)]
    pan: [f32; 2],
    /// 笔迹列表。
    #[serde(default)]
    strokes: Vec<StrokeDto>,
}

/// 单条笔迹。
#[derive(Debug, Serialize, Deserialize)]
struct StrokeDto {
    /// 采样点（画板坐标）。
    points: Vec<[f32; 2]>,
    /// RGBA 颜色。
    color: [u8; 4],
    /// 线宽（逻辑像素）。
    width: f32,
}

/// 默认导出目录 `data\blackboard`（不存在时创建）。
pub fn export_dir(data_dir: &Path) -> Result<PathBuf, String> {
    let dir = data_dir.join(EXPORT_DIR);
    std::fs::create_dir_all(&dir)
        .map_err(|err| format!("无法创建目录 {}：{err}", dir.display()))?;
    Ok(dir)
}

/// 默认导出文件名 `黑板笔记-YYYYMMDD-HHMMSS.json`。
pub fn default_file_name(now: DateTime<Local>) -> String {
    format!("黑板笔记-{}.json", now.format("%Y%m%d-%H%M%S"))
}

/// 把画板序列化为 JSON 文本。
pub fn to_json(board: &Board, exported_at: DateTime<Local>) -> Result<String, String> {
    let dto = FileDto {
        format: FORMAT.to_string(),
        version: VERSION,
        exported_at: exported_at.to_rfc3339_opts(SecondsFormat::Secs, true),
        current: board.current_index(),
        pages: board.pages().iter().map(export_page).collect(),
    };
    serde_json::to_string_pretty(&dto).map_err(|err| format!("生成笔记文件失败：{err}"))
}

/// 从 JSON 文本还原画板；格式或取值非法时返回中文错误，不修改任何调用方状态。
pub fn from_json(text: &str) -> Result<Board, String> {
    let dto: FileDto =
        serde_json::from_str(text).map_err(|err| format!("笔记文件不是合法的 JSON：{err}"))?;
    validate(&dto)?;
    Ok(to_board(dto))
}

/// 导出到指定路径：先写临时文件再替换，避免中途失败留下半截文件。
pub fn save_to(path: &Path, board: &Board, exported_at: DateTime<Local>) -> Result<(), String> {
    let json = to_json(board, exported_at)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("无法创建目录 {}：{err}", parent.display()))?;
    }
    let temp = temp_path(path);
    std::fs::write(&temp, json.as_bytes())
        .map_err(|err| format!("写入 {} 失败：{err}", temp.display()))?;
    if let Err(err) = std::fs::rename(&temp, path) {
        let _ = std::fs::remove_file(&temp);
        return Err(format!("保存 {} 失败：{err}", path.display()));
    }
    Ok(())
}

/// 从指定路径读取并还原画板（读取前检查文件大小上限）。
pub fn load_from(path: &Path) -> Result<Board, String> {
    let meta =
        std::fs::metadata(path).map_err(|err| format!("无法读取 {}：{err}", path.display()))?;
    if meta.len() > MAX_FILE_BYTES {
        return Err(format!(
            "笔记文件过大（{:.1} MB），上限 32 MB",
            meta.len() as f64 / (1024.0 * 1024.0)
        ));
    }
    let text = std::fs::read_to_string(path)
        .map_err(|err| format!("读取 {} 失败：{err}", path.display()))?;
    from_json(&text)
}

/// 临时文件名：`黑板笔记.json` → `黑板笔记.json.tmp`。
fn temp_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(TEMP_SUFFIX);
    PathBuf::from(name)
}

/// 画板页 → DTO。
fn export_page(page: &Page) -> PageDto {
    PageDto {
        pan: [page.pan.x, page.pan.y],
        strokes: page
            .strokes
            .iter()
            .map(|stroke| StrokeDto {
                points: stroke
                    .points
                    .iter()
                    .map(|point| [point.x, point.y])
                    .collect(),
                // 文件中保存非预乘 RGBA，便于阅读；不透明色的往返无损
                color: stroke.color.to_srgba_unmultiplied(),
                width: stroke.width,
            })
            .collect(),
    }
}

/// 校验文件结构与全部取值。
fn validate(dto: &FileDto) -> Result<(), String> {
    if dto.format != FORMAT {
        return Err(format!(
            "不是黑板笔记文件（format 应为 {FORMAT}，实际为 \"{}\"）",
            dto.format
        ));
    }
    if dto.version != VERSION {
        return Err(format!(
            "不支持的笔记文件版本 {}（当前支持 {VERSION}）",
            dto.version
        ));
    }
    if dto.pages.is_empty() {
        return Err("笔记文件没有任何页面".to_string());
    }
    if dto.pages.len() > MAX_PAGES {
        return Err(format!("页数 {} 超过上限 {MAX_PAGES}", dto.pages.len()));
    }

    let mut total_points = 0usize;
    for (page_index, page) in dto.pages.iter().enumerate() {
        let page_no = page_index + 1;
        check_pair(page.pan, &format!("第 {page_no} 页的视图平移量"))?;
        if page.strokes.len() > MAX_STROKES_PER_PAGE {
            return Err(format!(
                "第 {page_no} 页笔迹数 {} 超过上限 {MAX_STROKES_PER_PAGE}",
                page.strokes.len()
            ));
        }
        for (stroke_index, stroke) in page.strokes.iter().enumerate() {
            let stroke_no = stroke_index + 1;
            if stroke.points.is_empty() {
                return Err(format!("第 {page_no} 页第 {stroke_no} 条笔迹没有采样点"));
            }
            if stroke.points.len() > MAX_POINTS_PER_STROKE {
                return Err(format!(
                    "第 {page_no} 页第 {stroke_no} 条笔迹的采样点 {} 超过上限 {MAX_POINTS_PER_STROKE}",
                    stroke.points.len()
                ));
            }
            total_points += stroke.points.len();
            if total_points > MAX_TOTAL_POINTS {
                return Err(format!("笔记采样点总数超过上限 {MAX_TOTAL_POINTS}"));
            }
            if !stroke.width.is_finite() || !(WIDTH_RANGE.0..=WIDTH_RANGE.1).contains(&stroke.width)
            {
                return Err(format!(
                    "第 {page_no} 页第 {stroke_no} 条笔迹的线宽 {} 不在 {} – {} 之间",
                    stroke.width, WIDTH_RANGE.0, WIDTH_RANGE.1
                ));
            }
            for (point_index, point) in stroke.points.iter().enumerate() {
                check_pair(
                    *point,
                    &format!(
                        "第 {page_no} 页第 {stroke_no} 条笔迹的第 {} 个采样点",
                        point_index + 1
                    ),
                )?;
            }
        }
    }
    Ok(())
}

/// 校验一组坐标：必须是有限值且绝对值不超过上限。
fn check_pair(pair: [f32; 2], what: &str) -> Result<(), String> {
    for value in pair {
        if !value.is_finite() || value.abs() > MAX_COORDINATE {
            return Err(format!("{what}坐标非法（{value}）"));
        }
    }
    Ok(())
}

/// 已校验的 DTO → 画板（当前页夹紧，选择为空）。
fn to_board(dto: FileDto) -> Board {
    let pages: Vec<Page> = dto
        .pages
        .into_iter()
        .map(|page| Page {
            strokes: page
                .strokes
                .into_iter()
                .map(|stroke| {
                    Stroke::new(
                        stroke
                            .points
                            .into_iter()
                            .map(|[x, y]| pos2(x, y))
                            .collect::<Vec<Pos2>>(),
                        Color32::from_rgba_unmultiplied(
                            stroke.color[0],
                            stroke.color[1],
                            stroke.color[2],
                            stroke.color[3],
                        ),
                        stroke.width,
                    )
                })
                .collect(),
            pan: Vec2::new(page.pan[0], page.pan[1]),
        })
        .collect();
    Board::from_pages(pages, dto.current)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use egui::Color32;

    /// 固定时间，保证文件名与 exported_at 可断言。
    fn fixed_now() -> DateTime<Local> {
        Local.with_ymd_and_hms(2026, 12, 21, 10, 30, 5).unwrap()
    }

    fn temp_dir(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "classtools-blackboard-storage-{}-{}",
            name,
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("创建测试目录");
        root
    }

    /// 两页画板：第 1 页两条笔迹并有平移，第 2 页一条笔迹，当前页为第 2 页。
    fn sample_board() -> Board {
        let mut board = Board::new();
        board.add_stroke(Stroke::new(
            vec![pos2(10.5, 20.25), pos2(30.0, 40.0)],
            Color32::from_rgba_unmultiplied(255, 224, 107, 200),
            4.0,
        ));
        board.add_stroke(Stroke::new(
            vec![pos2(-5.0, 8.0), pos2(0.0, 0.0), pos2(5.0, -8.0)],
            Color32::from_rgba_unmultiplied(0, 0, 0, 255),
            12.5,
        ));
        board.pan_by(Vec2::new(14.0, -22.0));
        board.new_page();
        board.add_stroke(Stroke::new(
            vec![pos2(100.0, 100.0), pos2(120.0, 120.0)],
            Color32::WHITE,
            1.0,
        ));
        board
    }

    #[test]
    fn round_trip_keeps_pages_pan_colors_and_current() {
        let board = sample_board();
        let json = to_json(&board, fixed_now()).expect("导出应成功");
        assert!(json.contains("\"format\": \"classtools.blackboard\""));
        assert!(json.contains("\"version\": 1"));
        assert!(json.contains("2026-12-21T10:30:05+08:00"));

        let restored = from_json(&json).expect("导入应成功");
        assert_eq!(restored.page_count(), 2);
        assert_eq!(restored.current_index(), 1, "当前页应保留");

        // 第 1 页
        let first = &restored.pages()[0];
        assert_eq!(first.pan, Vec2::new(14.0, -22.0), "平移量应一致");
        assert_eq!(first.strokes.len(), 2);
        assert_eq!(first.strokes[0].points, board.pages()[0].strokes[0].points);
        assert_eq!(first.strokes[0].width, 4.0);
        assert_eq!(
            first.strokes[0].color,
            Color32::from_rgba_unmultiplied(255, 224, 107, 200),
            "颜色应完整往返"
        );
        assert_eq!(first.strokes[1].points.len(), 3);
        assert_eq!(first.strokes[1].width, 12.5);

        // 第 2 页
        let second = &restored.pages()[1];
        assert_eq!(second.pan, Vec2::ZERO);
        assert_eq!(second.strokes.len(), 1);
        assert_eq!(second.strokes[0].color, Color32::WHITE);

        // 导入后不带选择状态
        assert_eq!(restored.selection(), None);
        assert!(restored.selected().is_empty());
    }

    #[test]
    fn empty_board_round_trip() {
        let board = Board::new();
        let json = to_json(&board, fixed_now()).expect("导出应成功");
        let restored = from_json(&json).expect("导入应成功");
        assert_eq!(restored.page_count(), 1, "空白画板保留一页");
        assert_eq!(restored.page().strokes.len(), 0);
        assert_eq!(restored.current_index(), 0);
        assert!(!restored.has_ink());
    }

    #[test]
    fn current_index_is_clamped() {
        let mut value: serde_json::Value =
            serde_json::from_str(&to_json(&sample_board(), fixed_now()).unwrap()).unwrap();
        value["current"] = serde_json::json!(99);
        let restored = from_json(&value.to_string()).expect("当前页越界应被夹紧");
        assert_eq!(restored.current_index(), 1);
    }

    #[test]
    fn invalid_json_is_rejected() {
        let err = from_json("{ 这不是 JSON ").unwrap_err();
        assert!(err.contains("不是合法的 JSON"), "错误信息应明确：{err}");
        let err = from_json("{}").unwrap_err();
        assert!(err.contains("不是合法的 JSON"), "缺字段应报错：{err}");
    }

    #[test]
    fn unknown_format_is_rejected() {
        let json = r#"{"format":"other.tool","version":1,"pages":[{"strokes":[]}]}"#;
        let err = from_json(json).unwrap_err();
        assert!(err.contains("不是黑板笔记文件"), "错误信息应明确：{err}");
    }

    #[test]
    fn unsupported_version_is_rejected() {
        let json = r#"{"format":"classtools.blackboard","version":2,"pages":[{"strokes":[]}]}"#;
        let err = from_json(json).unwrap_err();
        assert!(
            err.contains("不支持的笔记文件版本 2"),
            "错误信息应明确：{err}"
        );
        assert!(err.contains("当前支持 1"));
    }

    #[test]
    fn limits_are_enforced() {
        // 页数超限
        let pages: Vec<PageDto> = (0..=MAX_PAGES)
            .map(|_| PageDto {
                pan: [0.0, 0.0],
                strokes: Vec::new(),
            })
            .collect();
        let err = validate(&FileDto {
            format: FORMAT.to_string(),
            version: VERSION,
            exported_at: String::new(),
            current: 0,
            pages,
        })
        .unwrap_err();
        assert!(err.contains("超过上限 200"), "{err}");

        // 单页笔迹数超限
        let strokes: Vec<StrokeDto> = (0..=MAX_STROKES_PER_PAGE)
            .map(|_| StrokeDto {
                points: vec![[0.0, 0.0]],
                color: [255, 255, 255, 255],
                width: 4.0,
            })
            .collect();
        let err = validate(&FileDto {
            format: FORMAT.to_string(),
            version: VERSION,
            exported_at: String::new(),
            current: 0,
            pages: vec![PageDto {
                pan: [0.0, 0.0],
                strokes,
            }],
        })
        .unwrap_err();
        assert!(err.contains("笔迹数 5001 超过上限 5000"), "{err}");
    }

    #[test]
    fn single_stroke_point_limit_is_enforced() {
        let points: Vec<[f32; 2]> = (0..=MAX_POINTS_PER_STROKE)
            .map(|index| [index as f32, 0.0])
            .collect();
        let err = validate(&FileDto {
            format: FORMAT.to_string(),
            version: VERSION,
            exported_at: String::new(),
            current: 0,
            pages: vec![PageDto {
                pan: [0.0, 0.0],
                strokes: vec![StrokeDto {
                    points,
                    color: [255, 255, 255, 255],
                    width: 4.0,
                }],
            }],
        })
        .unwrap_err();
        assert!(err.contains("超过上限 10000"), "{err}");
    }

    #[test]
    fn total_point_limit_is_enforced() {
        let stroke = || StrokeDto {
            points: vec![[1.0, 1.0]; MAX_POINTS_PER_STROKE],
            color: [255, 255, 255, 255],
            width: 4.0,
        };
        // 51 条 × 10000 点 = 510000 > 500000
        let err = validate(&FileDto {
            format: FORMAT.to_string(),
            version: VERSION,
            exported_at: String::new(),
            current: 0,
            pages: vec![PageDto {
                pan: [0.0, 0.0],
                strokes: (0..51).map(|_| stroke()).collect(),
            }],
        })
        .unwrap_err();
        assert!(err.contains("采样点总数超过上限"), "{err}");
    }

    #[test]
    fn invalid_values_are_rejected() {
        let bad_width = r#"{"format":"classtools.blackboard","version":1,"pages":[{"strokes":[
            {"points":[[0,0],[1,1]],"color":[255,255,255,255],"width":500.0}]}]}"#;
        let err = from_json(bad_width).unwrap_err();
        assert!(err.contains("线宽 500 不在 0.1 – 200 之间"), "{err}");

        let bad_point = r#"{"format":"classtools.blackboard","version":1,"pages":[{"strokes":[
            {"points":[[0,0],[2000000,1]],"color":[255,255,255,255],"width":4.0}]}]}"#;
        let err = from_json(bad_point).unwrap_err();
        assert!(err.contains("坐标非法"), "{err}");

        let bad_pan = r#"{"format":"classtools.blackboard","version":1,"pages":[{"pan":[0,1e9],
            "strokes":[]}]}"#;
        let err = from_json(bad_pan).unwrap_err();
        assert!(err.contains("视图平移量"), "{err}");

        let no_points = r#"{"format":"classtools.blackboard","version":1,"pages":[{"strokes":[
            {"points":[],"color":[255,255,255,255],"width":4.0}]}]}"#;
        let err = from_json(no_points).unwrap_err();
        assert!(err.contains("没有采样点"), "{err}");

        let no_pages = r#"{"format":"classtools.blackboard","version":1,"pages":[]}"#;
        let err = from_json(no_pages).unwrap_err();
        assert!(err.contains("没有任何页面"), "{err}");
    }

    #[test]
    fn failed_import_does_not_build_a_board() {
        // 校验失败时不会返回画板，调用方原有笔记因此不会被覆盖
        let mut board = Board::new();
        board.add_stroke(Stroke::new(
            vec![pos2(0.0, 0.0), pos2(1.0, 1.0)],
            Color32::WHITE,
            4.0,
        ));
        assert!(from_json("not json").is_err());
        assert_eq!(board.page().strokes.len(), 1, "原画板不受影响");
    }

    #[test]
    fn save_and_load_through_file() {
        let dir = temp_dir("file");
        let path = dir.join("黑板笔记-20261221-103005.json");
        let board = sample_board();

        save_to(&path, &board, fixed_now()).expect("写文件应成功");
        assert!(path.is_file());
        assert!(!temp_path(&path).exists(), "临时文件应在重命名后消失");

        let restored = load_from(&path).expect("读文件应成功");
        assert_eq!(restored.page_count(), 2);
        assert_eq!(restored.current_index(), 1);
        assert_eq!(restored.pages()[0].strokes[1].width, 12.5);

        // 覆盖同名文件同样成功
        save_to(&path, &Board::new(), fixed_now()).expect("覆盖写应成功");
        let replaced = load_from(&path).expect("读回应成功");
        assert_eq!(replaced.page_count(), 1);
        assert!(!replaced.has_ink());
    }

    #[test]
    fn load_reports_missing_file() {
        let dir = temp_dir("missing");
        let err = load_from(&dir.join("不存在.json")).unwrap_err();
        assert!(err.contains("无法读取"), "{err}");
    }

    #[test]
    fn export_dir_and_file_name_follow_convention() {
        let root = temp_dir("dirs");
        let dir = export_dir(&root).expect("创建导出目录");
        assert_eq!(dir, root.join("blackboard"));
        assert!(dir.is_dir(), "导出目录应自动创建");
        assert_eq!(
            default_file_name(fixed_now()),
            "黑板笔记-20261221-103005.json"
        );
    }
}
