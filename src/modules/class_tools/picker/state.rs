//! 已抽取名单与抽取历史持久化（`temp\class_tools\state.json`）。
//!
//! 结构：`{ "drawn": { "<source-key>": [id, ...] }, "history": [...] }`，
//! `source-key` 为配置中的 `source` 原文（相对文件名或外部绝对路径），
//! 因此不同数据源各自独立，互不影响；`history` 为最近的抽取历史（最新在前，
//! 最多 [`HISTORY_LIMIT`] 条），旧文件缺少该字段时视为空列表。
//!
//! 约定：
//! - 文件损坏或读取失败时记录警告并回退为空记录，不影响抽取功能；
//! - 写入采用“临时文件 + 原子替换”，Windows 下目标被占用时删除后重试一次；
//! - 记录只保存 id，姓名与分类始终以数据源为准，改名后不会产生脏数据；
//! - 重置已抽取名单不会清空历史，只有“清空历史”才会。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::core::paths::Paths;

/// 抽取历史最多保留的条数。
pub const HISTORY_LIMIT: usize = 50;

/// 单次抽取的历史记录。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DrawRecord {
    /// 抽取完成时间（本地时间 `YYYY-MM-DD HH:MM:SS`）。
    pub time: String,
    /// 数据源显示名（文件名）。
    pub source: String,
    /// 本次最终抽取的姓名（按抽取顺序）。
    pub names: Vec<String>,
}

/// 已抽取名单与抽取历史。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PickerState {
    /// 数据源键 → 已抽取的学生 id。
    pub drawn: BTreeMap<String, Vec<i64>>,
    /// 抽取历史（最新在前，最多 [`HISTORY_LIMIT`] 条）。
    #[serde(default)]
    pub history: Vec<DrawRecord>,
}

impl PickerState {
    /// 记录文件路径：`temp\class_tools\state.json`。
    pub fn file_path(paths: &Paths) -> PathBuf {
        paths.temp_sub("class_tools").join("state.json")
    }

    /// 读取记录：文件不存在视为空；损坏时记录警告并回退为空。
    pub fn load(paths: &Paths) -> Self {
        let path = Self::file_path(paths);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Self::default(),
            Err(err) => {
                log::warn!("读取班级抽取记录 {} 失败：{err}", path.display());
                return Self::default();
            }
        };
        let text = String::from_utf8_lossy(&bytes);
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        match serde_json::from_str::<Self>(text) {
            Ok(mut state) => {
                state.normalize();
                state
            }
            Err(err) => {
                log::warn!(
                    "班级抽取记录 {} 不是合法 JSON（{err}），已按空记录处理",
                    path.display()
                );
                Self::default()
            }
        }
    }

    /// 保存记录：先写 `state.json.tmp`，再原子替换。
    pub fn save(&self, paths: &Paths) -> anyhow::Result<()> {
        let file = Self::file_path(paths);
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| anyhow::anyhow!("创建目录 {} 失败：{err}", parent.display()))?;
        }
        let mut text = serde_json::to_string_pretty(self)
            .map_err(|err| anyhow::anyhow!("序列化班级抽取记录失败：{err}"))?;
        text.push('\n');

        let tmp = file.with_extension("json.tmp");
        fs::write(&tmp, text.as_bytes())
            .map_err(|err| anyhow::anyhow!("写入临时记录 {} 失败：{err}", tmp.display()))?;

        match fs::rename(&tmp, &file) {
            Ok(()) => Ok(()),
            Err(first) => {
                // Windows 下目标文件被占用时 rename 可能失败：删除目标后重试一次
                let _ = fs::remove_file(&file);
                fs::rename(&tmp, &file).map_err(|second| {
                    anyhow::anyhow!("替换班级抽取记录失败：{second}（首次错误：{first}）")
                })
            }
        }
    }

    /// 某数据源已抽取的 id（不存在时返回空切片）。
    pub fn drawn_ids(&self, source: &str) -> &[i64] {
        self.drawn
            .get(source.trim())
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// 某数据源已抽取的人数。
    pub fn drawn_count(&self, source: &str) -> usize {
        self.drawn_ids(source).len()
    }

    /// 追加已抽取 id（自动去重，保持先后顺序）。
    pub fn add_drawn(&mut self, source: &str, ids: &[i64]) {
        let key = source.trim();
        if key.is_empty() || ids.is_empty() {
            return;
        }
        let entry = self.drawn.entry(key.to_string()).or_default();
        for id in ids {
            if !entry.contains(id) {
                entry.push(*id);
            }
        }
    }

    /// 清空某数据源的抽取记录（其他数据源保持不变，历史不受影响）。
    pub fn reset(&mut self, source: &str) {
        let key = source.trim();
        if key.is_empty() {
            return;
        }
        self.drawn.remove(key);
    }

    /// 追加一条抽取历史（最新在前），超出上限时裁剪最旧的记录。
    pub fn add_history(&mut self, record: DrawRecord) {
        self.history.insert(0, record);
        self.history.truncate(HISTORY_LIMIT);
    }

    /// 清空抽取历史。
    pub fn clear_history(&mut self) {
        self.history.clear();
    }

    /// 规范化：去重 id、丢弃空键与空列表，历史裁剪到上限。
    fn normalize(&mut self) {
        self.drawn.retain(|key, ids| {
            let mut seen = BTreeSet::new();
            ids.retain(|id| seen.insert(*id));
            !key.trim().is_empty() && !ids.is_empty()
        });
        self.history.truncate(HISTORY_LIMIT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_paths(name: &str) -> Paths {
        let root = std::env::temp_dir().join(format!(
            "classtools-picker-state-{}-{}",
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
    fn save_and_load_roundtrip() {
        let paths = temp_paths("roundtrip");
        let mut state = PickerState::default();
        state.add_drawn("名单.csv", &[3, 1, 3]);
        state.add_drawn("D:\\外部\\名单.json", &[7]);

        state.save(&paths).expect("保存记录");
        assert!(PickerState::file_path(&paths).is_file());
        assert!(
            !PickerState::file_path(&paths)
                .with_extension("json.tmp")
                .exists(),
            "临时文件应已被替换"
        );

        let loaded = PickerState::load(&paths);
        assert_eq!(
            loaded.drawn_ids("名单.csv"),
            [3, 1],
            "重复 id 已去重且保持顺序"
        );
        assert_eq!(loaded.drawn_ids("D:\\外部\\名单.json"), [7]);
        assert_eq!(loaded, state);
    }

    #[test]
    fn corrupt_file_falls_back_to_empty() {
        let paths = temp_paths("corrupt");
        let file = PickerState::file_path(&paths);
        fs::create_dir_all(file.parent().expect("父目录")).expect("创建目录");
        fs::write(&file, "{ 这不是 JSON").expect("写入损坏记录");

        let state = PickerState::load(&paths);
        assert!(state.drawn.is_empty(), "损坏记录应回退为空");
        assert_eq!(state.drawn_count("名单.csv"), 0);
    }

    #[test]
    fn sources_are_isolated_and_reset_only_affects_current() {
        let paths = temp_paths("isolate");
        let mut state = PickerState::default();
        state.add_drawn("a.csv", &[1, 2]);
        state.add_drawn("b.json", &[9]);

        assert_eq!(state.drawn_count("a.csv"), 2);
        assert_eq!(state.drawn_count("b.json"), 1);
        state.reset("a.csv");
        assert_eq!(state.drawn_count("a.csv"), 0);
        assert_eq!(state.drawn_count("b.json"), 1, "重置只清空当前数据源");

        state.save(&paths).expect("保存");
        let loaded = PickerState::load(&paths);
        assert_eq!(loaded.drawn_count("a.csv"), 0);
        assert_eq!(loaded.drawn_ids("b.json"), [9]);
    }

    #[test]
    fn add_drawn_ignores_empty_source_and_duplicates() {
        let mut state = PickerState::default();
        state.add_drawn("  ", &[1]);
        state.add_drawn("名单.csv", &[]);
        assert!(state.drawn.is_empty());

        state.add_drawn(" 名单.csv ", &[2, 2, 4]);
        assert_eq!(state.drawn_ids("名单.csv"), [2, 4], "键会去除首尾空白");
    }

    fn record(time: &str, source: &str, names: &[&str]) -> DrawRecord {
        DrawRecord {
            time: time.to_string(),
            source: source.to_string(),
            names: names.iter().map(|name| (*name).to_string()).collect(),
        }
    }

    #[test]
    fn history_roundtrip_and_newest_first() {
        let paths = temp_paths("history-roundtrip");
        let mut state = PickerState::default();
        state.add_drawn("名单.csv", &[1, 2]);
        state.add_history(record("2026-12-25 10:00:00", "名单.csv", &["张三"]));
        state.add_history(record("2026-12-25 10:05:00", "名单.csv", &["李四", "王五"]));
        state.save(&paths).expect("保存记录");

        let loaded = PickerState::load(&paths);
        assert_eq!(loaded, state, "历史与已抽取名单应完整往返");
        assert_eq!(loaded.history.len(), 2);
        assert_eq!(loaded.history[0].time, "2026-12-25 10:05:00", "最新在前");
        assert_eq!(loaded.history[0].names, vec!["李四", "王五"]);
        assert_eq!(loaded.history[1].source, "名单.csv");
        assert_eq!(loaded.drawn_ids("名单.csv"), [1, 2]);
    }

    #[test]
    fn history_is_capped_at_limit() {
        let mut state = PickerState::default();
        for index in 0..(HISTORY_LIMIT + 10) {
            state.add_history(record(
                &format!("2026-12-25 10:{index:02}:00"),
                "名单.csv",
                &["张三"],
            ));
        }
        assert_eq!(state.history.len(), HISTORY_LIMIT, "最多保留 50 条");
        assert_eq!(
            state.history[0].time,
            format!("2026-12-25 10:{:02}:00", HISTORY_LIMIT + 9),
            "保留最新的记录"
        );
        assert_eq!(
            state.history[HISTORY_LIMIT - 1].time,
            "2026-12-25 10:10:00",
            "最旧的记录被裁剪"
        );
    }

    #[test]
    fn legacy_state_without_history_loads_as_empty_history() {
        let paths = temp_paths("legacy");
        let file = PickerState::file_path(&paths);
        fs::create_dir_all(file.parent().expect("父目录")).expect("创建目录");
        fs::write(&file, r#"{"drawn":{"名单.csv":[1,2]}}"#).expect("写入旧版记录");

        let state = PickerState::load(&paths);
        assert_eq!(state.drawn_ids("名单.csv"), [1, 2], "旧字段照常读取");
        assert!(state.history.is_empty(), "缺少 history 字段视为空历史");
    }

    #[test]
    fn invalid_history_entry_falls_back_to_empty_state() {
        let paths = temp_paths("invalid-history");
        let file = PickerState::file_path(&paths);
        fs::create_dir_all(file.parent().expect("父目录")).expect("创建目录");
        fs::write(
            &file,
            r#"{"drawn":{"名单.csv":[1]},"history":[{"time":1}]}"#,
        )
        .expect("写入损坏历史");

        let state = PickerState::load(&paths);
        assert!(state.history.is_empty(), "非法历史条目整体回退为空");
        assert!(state.drawn.is_empty(), "回退为空记录");
    }

    #[test]
    fn reset_keeps_history_and_clear_history_keeps_drawn() {
        let paths = temp_paths("reset-keeps-history");
        let mut state = PickerState::default();
        state.add_drawn("名单.csv", &[1, 2]);
        state.add_history(record("2026-12-25 10:00:00", "名单.csv", &["张三"]));

        state.reset("名单.csv");
        assert_eq!(state.drawn_count("名单.csv"), 0);
        assert_eq!(state.history.len(), 1, "重置已抽取名单不清空历史");

        state.add_drawn("名单.csv", &[3]);
        state.clear_history();
        assert!(state.history.is_empty());
        assert_eq!(state.drawn_ids("名单.csv"), [3], "清空历史不影响已抽取名单");

        state.save(&paths).expect("保存");
        let loaded = PickerState::load(&paths);
        assert!(loaded.history.is_empty());
        assert_eq!(loaded.drawn_ids("名单.csv"), [3]);
    }
}
