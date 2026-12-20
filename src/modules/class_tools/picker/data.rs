//! 班级名单数据源：`data\class\*.csv` / `*.json` 的发现与解析。
//!
//! CSV（UTF-8，自动去 BOM，首行为表头）：
//!
//! ```text
//! id,name,组,年级
//! 1,张三,1,高一
//! ```
//!
//! - 表头必须包含 `id` 与 `name`（列名比较忽略大小写），其余列均为分类维度，
//!   列名即维度显示名；`id` 为唯一整数，`name` 唯一；空单元格表示该维度无值。
//! - 空行跳过；重复/非法行跳过并写入 [`StudentData::warnings`]（含行号与原因）。
//!
//! JSON：
//!
//! ```json
//! { "source": "example-file", "data": [ { "id": 1, "name": "John",
//!   "category": [{ "info": "group", "value": "1" }] } ] }
//! ```
//!
//! - `source` 可省略（使用文件名主干）；`id`、`name` 必填；
//! - `category` 可选，元素固定使用 `info`（维度）与 `value`（值），
//!   缺失或为空的条目忽略；维度顺序按首次出现顺序；
//! - 非法记录跳过并写入警告，不中断整体解析。
//!
//! 数据源发现：扫描 `data\class\` 下的 `.csv` / `.json`（按文件名排序）；
//! 配置中的 `source` 可以是相对 `data\class\` 的文件名，也可以是外部绝对路径。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::core::paths::Paths;

/// 名单中的一名学生。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Student {
    /// 数据源内唯一的 id。
    pub id: i64,
    /// 数据源内唯一的姓名。
    pub name: String,
    /// 分类维度 → 值（空值维度不出现在这里）。
    pub categories: BTreeMap<String, String>,
}

/// 一个数据源解析后的完整名单。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StudentData {
    /// 数据来源名（CSV 为文件名主干；JSON 优先取 `source` 字段）。
    pub source: String,
    /// 分类维度（按首次出现顺序）。
    pub dimensions: Vec<String>,
    /// 学生列表。
    pub students: Vec<Student>,
    /// 被跳过的非法记录（含位置与原因）。
    pub warnings: Vec<String>,
}

impl StudentData {
    /// 某维度的全部取值（按首次出现顺序去重，忽略空值）。
    pub fn dimension_values(&self, dimension: &str) -> Vec<String> {
        let mut values = Vec::new();
        for student in &self.students {
            let Some(value) = student.categories.get(dimension) else {
                continue;
            };
            if value.is_empty() || values.iter().any(|item| item == value) {
                continue;
            }
            values.push(value.clone());
        }
        values
    }
}

/// 扫描 `data\class\` 下的数据源文件名（按文件名排序，目录不存在时返回空）。
pub fn list_sources(paths: &Paths) -> Vec<String> {
    let dir = paths.data_sub("class");
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(err) => {
            if err.kind() != std::io::ErrorKind::NotFound {
                log::warn!("读取班级数据源目录 {} 失败：{err}", dir.display());
            }
            return Vec::new();
        }
    };
    let mut files: Vec<String> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| is_data_file(path))
        .filter_map(|path| {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .collect();
    files.sort();
    files
}

/// 解析配置中的数据源路径：绝对路径原样使用，否则相对 `data\class\`。
pub fn resolve_path(paths: &Paths, source: &str) -> PathBuf {
    let source = source.trim();
    let path = Path::new(source);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        paths.data_sub("class").join(path)
    }
}

/// 读取并解析一个数据源；文件不存在或读取失败时返回中文错误。
pub fn load_source(paths: &Paths, source: &str) -> Result<StudentData, String> {
    let source = source.trim();
    if source.is_empty() {
        return Err("未选择数据源".to_string());
    }

    let path = resolve_path(paths, source);
    if !path.is_file() {
        return Err(format!("数据源不存在：{}", path.display()));
    }
    let bytes =
        fs::read(&path).map_err(|err| format!("读取数据源 {} 失败：{err}", path.display()))?;
    let text = String::from_utf8_lossy(&bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);

    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("未命名")
        .to_string();
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let data = match extension.as_str() {
        "csv" => parse_csv(text, &stem),
        "json" => parse_json(text, &stem),
        other => Err(format!(
            "不支持的数据源格式：{other}（仅支持 .csv / .json）"
        )),
    }?;

    if let Some(first) = data.warnings.first() {
        log::warn!(
            "班级数据源 {} 有 {} 条非法记录，例如：{}",
            path.display(),
            data.warnings.len(),
            first
        );
    }
    log::info!(
        "班级数据源 {} 已加载：{} 名学生，{} 个分类",
        path.display(),
        data.students.len(),
        data.dimensions.len()
    );
    Ok(data)
}

/// 解析 CSV 文本；`source` 为文件名主干（显示用）。
pub fn parse_csv(text: &str, source: &str) -> Result<StudentData, String> {
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .trim(csv::Trim::All)
        .from_reader(text.as_bytes());

    let mut records = reader.records();
    let Some(header) = records.next() else {
        return Ok(StudentData {
            source: source.to_string(),
            dimensions: Vec::new(),
            students: Vec::new(),
            warnings: Vec::new(),
        });
    };
    let header = header.map_err(|err| format!("读取 CSV 表头失败：{err}"))?;
    let header_line = header
        .position()
        .map_or(1, |position| position.line() as usize);
    let fields: Vec<&str> = header.iter().map(str::trim).collect();

    let id_index = fields
        .iter()
        .position(|name| name.eq_ignore_ascii_case("id"));
    let name_index = fields
        .iter()
        .position(|name| name.eq_ignore_ascii_case("name"));
    let (Some(id_index), Some(name_index)) = (id_index, name_index) else {
        return Err("CSV 表头缺少必需的 id 或 name 列".to_string());
    };

    let mut warnings = Vec::new();
    let mut dimensions: Vec<String> = Vec::new();
    let mut dimension_columns: Vec<(usize, String)> = Vec::new();
    for (index, name) in fields.iter().enumerate() {
        if index == id_index || index == name_index {
            continue;
        }
        if name.is_empty() {
            warnings.push(format!(
                "第 {header_line} 行：表头第 {} 列为空，已忽略",
                index + 1
            ));
            continue;
        }
        if dimensions.iter().any(|dimension| dimension == name) {
            continue;
        }
        dimensions.push((*name).to_string());
        dimension_columns.push((index, (*name).to_string()));
    }

    let mut students = Vec::new();
    let mut ids: BTreeSet<i64> = BTreeSet::new();
    let mut names: BTreeSet<String> = BTreeSet::new();
    for (offset, record) in records.enumerate() {
        let record = match record {
            Ok(record) => record,
            Err(err) => {
                let line = err.position().map_or(header_line + offset + 1, |position| {
                    position.line() as usize
                });
                warnings.push(format!("第 {line} 行：CSV 格式错误（{err}），已跳过"));
                continue;
            }
        };
        let line = record
            .position()
            .map_or(header_line + offset + 1, |position| {
                position.line() as usize
            });
        let id_text = record.get(id_index).unwrap_or("").trim();
        let name = record.get(name_index).unwrap_or("").trim();
        if id_text.is_empty() && name.is_empty() {
            // 空行跳过，不产生警告
            continue;
        }

        let Ok(id) = id_text.parse::<i64>() else {
            warnings.push(format!("第 {line} 行：id“{id_text}”不是整数，已跳过"));
            continue;
        };
        if ids.contains(&id) {
            warnings.push(format!("第 {line} 行：id {id} 重复，已跳过"));
            continue;
        }
        if name.is_empty() {
            warnings.push(format!("第 {line} 行：姓名为空，已跳过"));
            continue;
        }
        if names.contains(name) {
            warnings.push(format!("第 {line} 行：姓名“{name}”重复，已跳过"));
            continue;
        }

        let mut categories = BTreeMap::new();
        for (index, dimension) in &dimension_columns {
            let value = record.get(*index).unwrap_or("").trim();
            if !value.is_empty() {
                categories.insert(dimension.clone(), value.to_string());
            }
        }
        ids.insert(id);
        names.insert(name.to_string());
        students.push(Student {
            id,
            name: name.to_string(),
            categories,
        });
    }

    Ok(StudentData {
        source: source.to_string(),
        dimensions,
        students,
        warnings,
    })
}

/// 解析 JSON 文本；`stem` 为文件名主干（`source` 缺省时使用）。
pub fn parse_json(text: &str, stem: &str) -> Result<StudentData, String> {
    let root: Value = serde_json::from_str(text).map_err(|err| format!("JSON 解析失败：{err}"))?;
    let object = root
        .as_object()
        .ok_or_else(|| "JSON 根节点必须是对象".to_string())?;
    let source = object
        .get("source")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| stem.to_string());
    let data = object
        .get("data")
        .ok_or_else(|| "JSON 缺少 data 数组".to_string())?;
    let items = data
        .as_array()
        .ok_or_else(|| "JSON 的 data 必须是数组".to_string())?;

    let mut warnings = Vec::new();
    let mut dimensions: Vec<String> = Vec::new();
    let mut students = Vec::new();
    let mut ids: BTreeSet<i64> = BTreeSet::new();
    let mut names: BTreeSet<String> = BTreeSet::new();

    for (index, item) in items.iter().enumerate() {
        let position = index + 1;
        let Some(record) = item.as_object() else {
            warnings.push(format!("第 {position} 条记录：不是对象，已跳过"));
            continue;
        };
        let Some(id) = json_id(record.get("id")) else {
            warnings.push(format!("第 {position} 条记录：缺少有效的 id，已跳过"));
            continue;
        };
        let name = record
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if name.is_empty() {
            warnings.push(format!("第 {position} 条记录：缺少有效的 name，已跳过"));
            continue;
        }
        if ids.contains(&id) {
            warnings.push(format!("第 {position} 条记录：id {id} 重复，已跳过"));
            continue;
        }
        if names.contains(name) {
            warnings.push(format!("第 {position} 条记录：姓名“{name}”重复，已跳过"));
            continue;
        }

        let mut categories = BTreeMap::new();
        match record.get("category") {
            None => {}
            Some(value) if value.is_null() => {}
            Some(value) => match value.as_array() {
                Some(entries) => {
                    for entry in entries {
                        let Some(entry) = entry.as_object() else {
                            continue;
                        };
                        let info = entry
                            .get("info")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .unwrap_or("");
                        let value = entry
                            .get("value")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .unwrap_or("");
                        // 缺失或为空的分类条目直接忽略
                        if info.is_empty() || value.is_empty() {
                            continue;
                        }
                        if !dimensions.iter().any(|dimension| dimension == info) {
                            dimensions.push(info.to_string());
                        }
                        categories.insert(info.to_string(), value.to_string());
                    }
                }
                None => warnings.push(format!("第 {position} 条记录：category 不是数组，已忽略")),
            },
        }

        ids.insert(id);
        names.insert(name.to_string());
        students.push(Student {
            id,
            name: name.to_string(),
            categories,
        });
    }

    Ok(StudentData {
        source,
        dimensions,
        students,
        warnings,
    })
}

/// 读取 JSON 的 id 字段：支持整数、整值浮点与数字字符串。
fn json_id(value: Option<&Value>) -> Option<i64> {
    let value = value?;
    if let Some(id) = value.as_i64() {
        return Some(id);
    }
    if let Some(id) = value.as_u64() {
        return i64::try_from(id).ok();
    }
    if let Some(number) = value.as_f64() {
        let integral = number.fract() == 0.0 && number.abs() <= i64::MAX as f64;
        return integral.then_some(number as i64);
    }
    value
        .as_str()
        .and_then(|text| text.trim().parse::<i64>().ok())
}

/// 是否为支持的名单文件（`.csv` / `.json`）。
fn is_data_file(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("csv") || ext.eq_ignore_ascii_case("json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_paths(name: &str) -> Paths {
        let root = std::env::temp_dir().join(format!(
            "classtools-picker-data-{}-{}",
            name,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("创建测试目录");
        let paths = Paths::at(root);
        paths.ensure_all().expect("创建运行目录");
        paths
    }

    #[test]
    fn csv_with_chinese_headers_parses_students_and_dimensions() {
        let text = "id,name,组,年级\n1,张三,1,高一\n2,李四,3,高二\n";
        let data = parse_csv(text, "名单").expect("解析 CSV");
        assert_eq!(data.source, "名单");
        assert_eq!(data.dimensions, vec!["组", "年级"]);
        assert_eq!(data.students.len(), 2);
        assert_eq!(data.students[0].id, 1);
        assert_eq!(data.students[0].name, "张三");
        assert_eq!(
            data.students[0].categories.get("组").map(String::as_str),
            Some("1")
        );
        assert_eq!(
            data.students[1].categories.get("年级").map(String::as_str),
            Some("高二")
        );
        assert!(data.warnings.is_empty(), "合法数据不应有警告");
        assert_eq!(data.dimension_values("组"), vec!["1", "3"]);
    }

    #[test]
    fn blank_cells_mean_no_value() {
        let data = parse_csv("id,name,组\n1,张三,\n", "名单").expect("解析 CSV");
        assert_eq!(data.students.len(), 1);
        assert!(data.students[0].categories.is_empty());
        assert_eq!(data.dimension_values("组"), Vec::<String>::new());
    }

    #[test]
    fn blank_lines_are_skipped() {
        let data = parse_csv("id,name,组\n1,张三,1\n\n2,李四,3\n", "名单").expect("解析 CSV");
        assert_eq!(data.students.len(), 2);
        assert!(
            data.warnings.is_empty(),
            "空行不应产生警告：{:?}",
            data.warnings
        );
    }

    #[test]
    fn duplicate_and_invalid_rows_are_reported_with_line_numbers() {
        let text = "id,name,组\n1,张三,1\n1,李四,2\n2,张三,3\nx,王五,1\n";
        let data = parse_csv(text, "名单").expect("解析 CSV");
        assert_eq!(data.students.len(), 1, "只保留第一行合法数据");
        assert_eq!(data.warnings.len(), 3);
        assert!(data.warnings[0].contains("第 3 行"), "{}", data.warnings[0]);
        assert!(data.warnings[0].contains("id 1 重复"));
        assert!(data.warnings[1].contains("第 4 行"));
        assert!(data.warnings[1].contains("姓名“张三”重复"));
        assert!(data.warnings[2].contains("第 5 行"));
        assert!(data.warnings[2].contains("不是整数"));
    }

    #[test]
    fn csv_header_requires_id_and_name() {
        let error = parse_csv("编号,姓名\n1,张三\n", "名单").expect_err("缺少表头");
        assert!(error.contains("id"), "{error}");
        assert!(error.contains("name"), "{error}");
    }

    #[test]
    fn empty_csv_has_no_students() {
        let data = parse_csv("id,name\n", "空名单").expect("空表头");
        assert!(data.students.is_empty());
        assert!(data.dimensions.is_empty());
        assert!(data.warnings.is_empty());
    }

    #[test]
    fn json_parses_dimensions_in_first_appearance_order() {
        let text = r#"{
            "source": "示例",
            "data": [
                {"id": 1, "name": "张三", "category": [{"info": "年级", "value": "高一"}, {"info": "组", "value": "1"}]},
                {"id": 2, "name": "李四", "category": [{"info": "组", "value": "3"}]}
            ]
        }"#;
        let data = parse_json(text, "文件名").expect("解析 JSON");
        assert_eq!(data.source, "示例");
        assert_eq!(data.dimensions, vec!["年级", "组"]);
        assert_eq!(data.students.len(), 2);
        assert_eq!(
            data.students[0].categories.get("组").map(String::as_str),
            Some("1")
        );
        assert_eq!(data.dimension_values("组"), vec!["1", "3"]);
        assert!(data.warnings.is_empty());
    }

    #[test]
    fn json_source_defaults_to_stem_and_empty_entries_are_ignored() {
        let text = r#"{"data": [{"id": 1, "name": "张三",
            "category": [{"info": "", "value": "1"}, {"info": "组"}, {"value": "3"}]}]}"#;
        let data = parse_json(text, "名单文件").expect("解析 JSON");
        assert_eq!(data.source, "名单文件");
        assert!(data.dimensions.is_empty());
        assert!(data.students[0].categories.is_empty());
        assert!(data.warnings.is_empty(), "空分类条目静默忽略");
    }

    #[test]
    fn json_invalid_records_are_skipped() {
        let text = r#"{"data": [
            {"name": "无 id"},
            {"id": 2},
            {"id": 3, "name": "王五"},
            {"id": 3, "name": "重复 id"},
            {"id": 4, "name": "王五"}
        ]}"#;
        let data = parse_json(text, "名单").expect("解析 JSON");
        assert_eq!(data.students.len(), 1);
        assert_eq!(data.students[0].name, "王五");
        assert_eq!(data.warnings.len(), 4);
        assert!(data.warnings[0].contains("id"));
        assert!(data.warnings[1].contains("name"));
        assert!(data.warnings[2].contains("id 3 重复"));
        assert!(data.warnings[3].contains("姓名“王五”重复"));
    }

    #[test]
    fn json_invalid_text_reports_chinese_error() {
        let error = parse_json("{ 这不是 JSON", "名单").expect_err("非法 JSON");
        assert!(error.contains("JSON 解析失败"), "{error}");

        let error = parse_json(r#"{"items": []}"#, "名单").expect_err("缺少 data");
        assert!(error.contains("data"), "{error}");
    }

    #[test]
    fn empty_json_has_no_students() {
        let data = parse_json(r#"{"data": []}"#, "空名单").expect("空名单");
        assert!(data.students.is_empty());
        assert!(data.dimensions.is_empty());
        assert!(data.warnings.is_empty());
    }

    #[test]
    fn load_source_handles_bom_and_missing_files() {
        let paths = temp_paths("bom");
        let dir = paths.data_sub("class");
        fs::write(dir.join("名单.csv"), "\u{feff}id,name,组\r\n1,张三,1\r\n").expect("写入");

        let data = load_source(&paths, "名单.csv").expect("读取 CSV");
        assert_eq!(data.students.len(), 1);
        assert_eq!(data.students[0].name, "张三");

        let error = load_source(&paths, "不存在.csv").expect_err("文件不存在");
        assert!(error.contains("数据源不存在"), "{error}");

        let error = load_source(&paths, "  ").expect_err("空数据源");
        assert!(error.contains("未选择数据源"), "{error}");

        fs::write(dir.join("名单.txt"), "id,name\n").expect("写入");
        let error = load_source(&paths, "名单.txt").expect_err("不支持的类型");
        assert!(error.contains("不支持"), "{error}");
    }

    #[test]
    fn list_sources_sorts_data_files() {
        let paths = temp_paths("list");
        let dir = paths.data_sub("class");
        fs::write(dir.join("b.json"), r#"{"data": []}"#).expect("写入");
        fs::write(dir.join("a.csv"), "id,name\n").expect("写入");
        fs::write(dir.join("ignore.txt"), "").expect("写入");

        assert_eq!(list_sources(&paths), vec!["a.csv", "b.json"]);
    }
}
