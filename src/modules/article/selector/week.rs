//! 内置 `week` 选择器：按星期时段固定显示文章。
//!
//! 行为（与旧版星期选择器一致）：
//! - `ranges` 为多个**互不重叠**的星期范围（1=周一 … 7=周日），最多 7 行；
//! - 同一范围覆盖的几天显示同一篇文章，范围之外的星期不显示一文；
//! - 分配结果按“本周周一日期 + 范围键”持久化到 `temp\article\week_state.json`，
//!   跨周自动失效；文章被删除导致键失效时重新抽取；
//! - 只在跨天时重新判断，因此 [`ArticleSelector::refresh_seconds`] 返回 0。

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::PathBuf;

use chrono::{Datelike, Duration, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::core::history::HistoryKind;
use crate::core::paths::Paths;

use super::{ArticleSelector, SelectRequest, int_field, random_below, unseen_keys};

/// 状态文件名（位于 `temp\article\`）。
const STATE_FILE: &str = "week_state.json";
/// 默认时段（两段：周一至周三、周四至周日）。
const DEFAULT_RANGES: [(u32, u32); 2] = [(1, 3), (4, 7)];

/// 一个星期的范围（含首尾，1=周一 … 7=周日）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DayRange {
    /// 起始星期。
    pub start: u32,
    /// 结束星期。
    pub end: u32,
}

/// 时段解析结果。
#[derive(Debug, Clone, Default)]
pub struct RangeParse {
    /// 配置中是否显式给出 `ranges` 数组。
    pub configured: bool,
    /// 合法且互不重叠的时段。
    pub ranges: Vec<DayRange>,
    /// 被忽略时段的说明（设置页提示用）。
    pub problems: Vec<String>,
}

impl RangeParse {
    /// 实际生效的时段：未配置时使用整周。
    pub fn effective(&self) -> Vec<DayRange> {
        if self.configured {
            self.ranges.clone()
        } else {
            vec![DayRange { start: 1, end: 7 }]
        }
    }

    /// 某星期（1=周一 … 7=周日）所属的时段。
    pub fn range_of(&self, weekday: u32) -> Option<DayRange> {
        self.effective()
            .into_iter()
            .find(|range| weekday >= range.start && weekday <= range.end)
    }
}

/// 解析 `ranges`：编号越界、起始晚于结束、与其他时段重叠的项被忽略并记录说明。
pub fn parse_ranges(config: &Value) -> RangeParse {
    let Some(items) = config.get("ranges").and_then(Value::as_array) else {
        return RangeParse::default();
    };

    let mut parsed = RangeParse {
        configured: true,
        ..RangeParse::default()
    };
    for (index, item) in items.iter().enumerate() {
        let label = format!("时段 {}", index + 1);
        let (Some(start), Some(end)) = (int_field(item, &["start"]), int_field(item, &["end"]))
        else {
            parsed
                .problems
                .push(format!("{label} 缺少起始日或结束日，已忽略"));
            continue;
        };
        if !(1..=7).contains(&start) || !(1..=7).contains(&end) {
            parsed
                .problems
                .push(format!("{label} 的星期超出 1-7，已忽略"));
            continue;
        }
        if start > end {
            parsed
                .problems
                .push(format!("{label} 的起始日晚于结束日，已忽略"));
            continue;
        }

        let candidate = DayRange {
            start: start as u32,
            end: end as u32,
        };
        if parsed
            .ranges
            .iter()
            .any(|range| candidate.start <= range.end && candidate.end >= range.start)
        {
            parsed
                .problems
                .push(format!("{label} 与其他时段重叠，已忽略"));
            continue;
        }
        parsed.ranges.push(candidate);
    }
    parsed
}

/// 星期时段选择器（无跨帧状态，事实来源为状态文件）。
pub struct WeekSelector;

impl ArticleSelector for WeekSelector {
    fn id(&self) -> &'static str {
        "week"
    }

    fn name(&self) -> &'static str {
        "星期时段"
    }

    fn description(&self) -> &'static str {
        "同一星期范围内固定显示同一篇一文"
    }

    fn schema(&self) -> Value {
        let default: Vec<Value> = DEFAULT_RANGES
            .iter()
            .map(|(start, end)| json!({ "start": start, "end": end }))
            .collect();
        json!({
            "items": [{
                "key": "ranges",
                "type": "dayRangeList",
                "label": "时间段",
                "hint": "1=周一 … 7=周日；同一范围显示同一篇，范围不能重叠",
                "max": 7,
                "default": default
            }]
        })
    }

    fn default_config(&self) -> Value {
        let ranges: Vec<Value> = DEFAULT_RANGES
            .iter()
            .map(|(start, end)| json!({ "start": start, "end": end }))
            .collect();
        json!({ "ranges": ranges })
    }

    fn refresh_seconds(&self, _config: &Value) -> i64 {
        0
    }

    fn warning(&self, config: &Value) -> Option<String> {
        let parsed = parse_ranges(config);
        let mut messages = parsed.problems.clone();
        if parsed.configured && parsed.ranges.is_empty() {
            messages.push("没有有效时段，一文将不显示".to_string());
        }
        (!messages.is_empty()).then(|| messages.join("；"))
    }

    fn select(&mut self, request: &mut SelectRequest<'_>) -> Option<usize> {
        let weekday = request.today.weekday().number_from_monday();
        let parsed = parse_ranges(request.config);
        // 当天不属于任何时段：不显示一文
        let range = parsed.range_of(weekday)?;

        let week = monday_of(request.today).format("%Y-%m-%d").to_string();
        let range_key = format!("{}-{}", range.start, range.end);
        let mut assignments = load_state(request.paths, &week);

        if let Some(key) = assignments.get(&range_key) {
            if let Some(index) = request.keys.iter().position(|item| item == key) {
                // 本周该范围已分配：保持同一篇
                return Some(index);
            }
            log::info!("一文星期时段已分配的文章不存在（键 {key}），重新选择");
        }

        // 尽量不与其他时段已分配的文章重复
        let reserved: HashSet<String> = assignments
            .iter()
            .filter(|(key, _)| key.as_str() != range_key.as_str())
            .map(|(_, value)| value.clone())
            .collect();
        let index = pick(request, &reserved)?;
        if let Some(key) = request.keys.get(index) {
            assignments.insert(range_key, key.clone());
            if let Err(err) = save_state(request.paths, &week, &assignments) {
                log::warn!("写入一文星期时段状态失败：{err}");
            }
        }
        Some(index)
    }
}

/// 随机选一篇：优先未看过且未被其他时段占用，不足时清空记录、再不足时允许重复。
fn pick(request: &SelectRequest<'_>, reserved: &HashSet<String>) -> Option<usize> {
    let count = request.articles.len();
    if count == 0 {
        return None;
    }

    let mut list = candidates(request, reserved, false);
    if list.is_empty() {
        if let Err(err) = request.history.clear(HistoryKind::Article) {
            log::warn!("清空一文已看记录失败：{err}");
        }
        list = candidates(request, reserved, false);
        if list.is_empty() {
            list = candidates(request, reserved, true);
        }
    }
    if list.is_empty() {
        return Some(request.current.unwrap_or(0).min(count - 1));
    }
    Some(list[random_below(list.len())])
}

/// 候选下标：排除当前篇（文章多于一篇时）、已看文章与其他时段占用的文章。
fn candidates(
    request: &SelectRequest<'_>,
    reserved: &HashSet<String>,
    ignore_reserved: bool,
) -> Vec<usize> {
    let count = request.articles.len();
    let unseen = unseen_keys(&*request.history, request.articles);

    (0..count)
        .filter(|index| {
            if count > 1 && Some(*index) == request.current {
                return false;
            }
            let Some(key) = request.keys.get(*index) else {
                return false;
            };
            if key.is_empty() || !unseen.contains(key) {
                return false;
            }
            ignore_reserved || !reserved.contains(key)
        })
        .collect()
}

/// 所在周的周一（用日期直接换算，不受夏令时影响）。
fn monday_of(date: NaiveDate) -> NaiveDate {
    let weekday = i64::from(date.weekday().number_from_monday());
    date - Duration::days(weekday - 1)
}

/// 状态文件路径。
fn state_path(paths: &Paths) -> PathBuf {
    paths.temp_sub("article").join(STATE_FILE)
}

/// 状态文件结构。
#[derive(Debug, Default, Serialize, Deserialize)]
struct WeekState {
    /// 本周周一日期 `YYYY-MM-DD`，不一致时状态自动失效。
    #[serde(rename = "weekStart", default)]
    week_start: String,
    /// 范围键（`起始-结束`）→ 文章稳定键。
    #[serde(default)]
    assignments: BTreeMap<String, String>,
}

/// 读取本周分配；跨周或解析失败时返回空表。
fn load_state(paths: &Paths, week: &str) -> BTreeMap<String, String> {
    let path = state_path(paths);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) => {
            if err.kind() != std::io::ErrorKind::NotFound {
                log::warn!("读取一文星期时段状态 {} 失败：{err}", path.display());
            }
            return BTreeMap::new();
        }
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    match serde_json::from_str::<WeekState>(text) {
        Ok(state) if state.week_start == week => state.assignments,
        Ok(_) => BTreeMap::new(),
        Err(err) => {
            log::warn!("一文星期时段状态解析失败：{err}");
            BTreeMap::new()
        }
    }
}

/// 写入本周分配。
fn save_state(
    paths: &Paths,
    week: &str,
    assignments: &BTreeMap<String, String>,
) -> anyhow::Result<()> {
    let path = state_path(paths);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| anyhow::anyhow!("创建目录 {} 失败：{err}", parent.display()))?;
    }
    let state = WeekState {
        week_start: week.to_string(),
        assignments: assignments.clone(),
    };
    let text = serde_json::to_string_pretty(&state)
        .map_err(|err| anyhow::anyhow!("序列化一文星期时段状态失败：{err}"))?;
    fs::write(&path, text).map_err(|err| anyhow::anyhow!("写入 {} 失败：{err}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::super::SelectReason;
    use super::*;
    use crate::core::history::History;
    use chrono::NaiveDate;

    fn temp_paths(name: &str) -> Paths {
        let root = std::env::temp_dir().join(format!(
            "classtools-article-week-{}-{}",
            name,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("创建测试目录");
        let paths = Paths::at(root);
        paths.ensure_all().expect("创建运行目录");
        paths
    }

    fn date(year: i32, month: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(year, month, day).expect("合法日期")
    }

    /// 2026-12-21 为周一。
    fn monday() -> NaiveDate {
        date(2026, 12, 21)
    }

    struct Fixture {
        paths: Paths,
        history: History,
        articles: Vec<String>,
        keys: Vec<String>,
    }

    impl Fixture {
        fn new(name: &str, count: usize) -> Self {
            let paths = temp_paths(name);
            let history = History::new(paths.clone());
            let articles: Vec<String> = (0..count).map(|index| format!("第{index}篇")).collect();
            let keys = articles
                .iter()
                .map(|text| History::key_of_text(text))
                .collect();
            Self {
                paths,
                history,
                articles,
                keys,
            }
        }

        fn select(
            &mut self,
            selector: &mut WeekSelector,
            config: &Value,
            today: NaiveDate,
        ) -> Option<usize> {
            let mut request = SelectRequest {
                articles: &self.articles,
                keys: &self.keys,
                history: &mut self.history,
                paths: &self.paths,
                config,
                current: None,
                reason: SelectReason::Config,
                today,
            };
            selector.select(&mut request)
        }
    }

    fn two_ranges() -> Value {
        json!({ "ranges": [{ "start": 1, "end": 3 }, { "start": 4, "end": 7 }] })
    }

    #[test]
    fn parses_valid_ranges() {
        let parsed = parse_ranges(&two_ranges());
        assert!(parsed.configured);
        assert_eq!(
            parsed.ranges,
            vec![DayRange { start: 1, end: 3 }, DayRange { start: 4, end: 7 }]
        );
        assert!(parsed.problems.is_empty());
        assert_eq!(parsed.range_of(2), Some(DayRange { start: 1, end: 3 }));
        assert_eq!(parsed.range_of(7), Some(DayRange { start: 4, end: 7 }));
    }

    #[test]
    fn missing_ranges_means_whole_week() {
        let parsed = parse_ranges(&json!({}));
        assert!(!parsed.configured);
        assert_eq!(
            parsed.effective(),
            vec![DayRange { start: 1, end: 7 }],
            "未配置时按整周处理"
        );
        assert_eq!(parsed.range_of(5), Some(DayRange { start: 1, end: 7 }));
    }

    #[test]
    fn ignores_invalid_and_overlapping_ranges() {
        let config = json!({ "ranges": [
            { "start": 1, "end": 3 },
            { "start": 3, "end": 5 },
            { "start": 6, "end": 4 },
            { "start": 0, "end": 2 },
            { "start": 6, "end": 7 }
        ] });
        let parsed = parse_ranges(&config);
        assert_eq!(
            parsed.ranges,
            vec![DayRange { start: 1, end: 3 }, DayRange { start: 6, end: 7 }]
        );
        assert_eq!(parsed.problems.len(), 3, "{:?}", parsed.problems);

        let selector = WeekSelector;
        let warning = selector.warning(&config).expect("应有提示");
        assert!(warning.contains("重叠"), "{warning}");
    }

    #[test]
    fn explicit_empty_ranges_hides_article() {
        let mut fixture = Fixture::new("empty-ranges", 3);
        let mut selector = WeekSelector;
        let config = json!({ "ranges": [] });
        assert_eq!(fixture.select(&mut selector, &config, monday()), None);
        assert!(selector.warning(&config).is_some());
    }

    #[test]
    fn selects_same_article_for_days_in_range() {
        let mut fixture = Fixture::new("same-range", 6);
        let config = two_ranges();
        let mut selector = WeekSelector;

        let first = fixture
            .select(&mut selector, &config, monday())
            .expect("周一应有文章");
        // 同范围的周二、周三保持同一篇
        let tuesday = date(2026, 12, 22);
        let wednesday = date(2026, 12, 23);
        assert_eq!(fixture.select(&mut selector, &config, tuesday), Some(first));
        assert_eq!(
            fixture.select(&mut selector, &config, wednesday),
            Some(first)
        );

        // 状态文件已写入
        let state = load_state(&fixture.paths, "2026-12-21");
        assert_eq!(state.get("1-3"), Some(&fixture.keys[first]));
    }

    #[test]
    fn different_range_picks_different_article() {
        let mut fixture = Fixture::new("other-range", 6);
        let config = two_ranges();
        let mut selector = WeekSelector;

        let first = fixture
            .select(&mut selector, &config, monday())
            .expect("周一应有文章");
        // 周五属于第二段，且 3 篇未看文章足够，应不同于第一段
        let friday = date(2026, 12, 25);
        let second = fixture
            .select(&mut selector, &config, friday)
            .expect("周五应有文章");
        assert_ne!(first, second, "不同时段应尽量分配不同文章");

        let state = load_state(&fixture.paths, "2026-12-21");
        assert_eq!(state.len(), 2);
        assert_eq!(state.get("4-7"), Some(&fixture.keys[second]));
    }

    #[test]
    fn outside_ranges_hides_article() {
        let mut fixture = Fixture::new("outside", 3);
        let mut selector = WeekSelector;
        let config = json!({ "ranges": [{ "start": 1, "end": 2 }] });
        let friday = date(2026, 12, 25);
        assert_eq!(fixture.select(&mut selector, &config, friday), None);
    }

    #[test]
    fn next_week_state_resets() {
        let mut fixture = Fixture::new("week-reset", 6);
        let config = two_ranges();
        let mut selector = WeekSelector;

        // 预置上周状态（跨周自动失效）
        let mut assignments = BTreeMap::new();
        assignments.insert("1-3".to_string(), fixture.keys[0].clone());
        save_state(&fixture.paths, "2026-12-14", &assignments).expect("写入状态");

        let picked = fixture
            .select(&mut selector, &config, monday())
            .expect("周一应有文章");
        // 上周分配失效后重新抽取：新的状态文件以本周为键
        let state = load_state(&fixture.paths, "2026-12-21");
        assert_eq!(state.get("1-3"), Some(&fixture.keys[picked]));
        assert_eq!(load_state(&fixture.paths, "2026-12-14"), BTreeMap::new());
    }

    #[test]
    fn stale_key_is_repicked() {
        let mut fixture = Fixture::new("stale", 4);
        let config = two_ranges();
        let mut selector = WeekSelector;

        let mut assignments = BTreeMap::new();
        assignments.insert("1-3".to_string(), "deadbeefdeadbeef".to_string());
        save_state(&fixture.paths, "2026-12-21", &assignments).expect("写入状态");

        let picked = fixture
            .select(&mut selector, &config, monday())
            .expect("周一应有文章");
        let state = load_state(&fixture.paths, "2026-12-21");
        assert_eq!(state.get("1-3"), Some(&fixture.keys[picked]));
        assert_ne!(
            state.get("1-3").map(String::as_str),
            Some("deadbeefdeadbeef")
        );
    }

    #[test]
    fn state_file_roundtrip() {
        let paths = temp_paths("roundtrip");
        let mut assignments = BTreeMap::new();
        assignments.insert("1-3".to_string(), "abc".to_string());
        assignments.insert("4-7".to_string(), "def".to_string());
        save_state(&paths, "2026-12-21", &assignments).expect("写入状态");

        assert_eq!(load_state(&paths, "2026-12-21"), assignments);
        assert!(load_state(&paths, "2026-12-28").is_empty());
        assert!(state_path(&paths).is_file());

        // 损坏文件不 panic
        fs::write(state_path(&paths), "{ broken").expect("写入损坏状态");
        assert!(load_state(&paths, "2026-12-21").is_empty());
    }

    #[test]
    fn monday_of_same_week_is_stable() {
        assert_eq!(monday_of(monday()), monday());
        assert_eq!(
            monday_of(date(2026, 12, 27)),
            monday(),
            "周日归属于本周周一"
        );
        assert_eq!(monday_of(date(2026, 12, 28)), date(2026, 12, 28));
    }
}
