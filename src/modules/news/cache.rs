//! 新闻缓存：`temp\news\last.json`，保存最近一次成功获取的数据。
//!
//! - 内容为 `{ fetched_at, data }`，`fetched_at` 使用 RFC3339 字符串；
//! - 写入先写 `last.json.tmp` 再改名，避免中断留下半截 JSON；
//! - 读取时文件不存在直接返回 `None`，内容损坏则记录警告后忽略，
//!   缓存只是兜底展示，任何异常都不能影响正常刷新。

use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};

use super::api::NewsData;

/// 缓存文件名。
pub const CACHE_FILE: &str = "last.json";
/// 写入用临时文件名（完成后改名为 [`CACHE_FILE`]）。
const TMP_FILE: &str = "last.json.tmp";

/// 缓存内容。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CacheEntry {
    /// 获取时刻（RFC3339）。
    pub fetched_at: String,
    /// 接口数据。
    pub data: NewsData,
}

impl CacheEntry {
    /// 缓存时刻（本地时间）；字符串非法时返回 `None`。
    pub fn fetched_local(&self) -> Option<DateTime<Local>> {
        DateTime::parse_from_rfc3339(self.fetched_at.trim())
            .ok()
            .map(|time| time.with_timezone(&Local))
    }
}

/// 缓存文件路径（`dir` 为 `temp\news`）。
pub fn path(dir: &Path) -> PathBuf {
    dir.join(CACHE_FILE)
}

/// 读取缓存；文件不存在、读取失败或内容损坏时返回 `None`。
pub fn load(dir: &Path) -> Option<CacheEntry> {
    let file = path(dir);
    let bytes = match fs::read(&file) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
        Err(err) => {
            log::warn!("读取新闻缓存 {} 失败：{err}", file.display());
            return None;
        }
    };

    let text = String::from_utf8_lossy(&bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    match serde_json::from_str::<CacheEntry>(text) {
        Ok(entry) if entry.data.news.is_empty() => {
            log::warn!("新闻缓存 {} 不含新闻条目，已忽略", file.display());
            None
        }
        Ok(entry) => Some(entry),
        Err(err) => {
            log::warn!("新闻缓存 {} 已损坏（{err}），已忽略", file.display());
            None
        }
    }
}

/// 原子写入缓存：先写 `last.json.tmp`，再改名覆盖 `last.json`。
pub fn save(dir: &Path, entry: &CacheEntry) -> anyhow::Result<()> {
    fs::create_dir_all(dir).map_err(|err| anyhow::anyhow!("创建新闻缓存目录失败：{err}"))?;

    let mut text = serde_json::to_string_pretty(entry)
        .map_err(|err| anyhow::anyhow!("序列化新闻缓存失败：{err}"))?;
    text.push('\n');

    let tmp = dir.join(TMP_FILE);
    fs::write(&tmp, text.as_bytes())
        .map_err(|err| anyhow::anyhow!("写入新闻缓存临时文件失败：{err}"))?;

    let file = path(dir);
    match fs::rename(&tmp, &file) {
        Ok(()) => Ok(()),
        Err(first) => {
            // Windows 下目标文件被占用时 rename 可能失败：删除目标后重试一次
            let _ = fs::remove_file(&file);
            fs::rename(&tmp, &file).map_err(|second| {
                anyhow::anyhow!("替换新闻缓存失败：{second}（首次错误：{first}）")
            })
        }
    }
}

/// 缓存文件大小（字节）；文件不存在时为 `None`。
pub fn file_size(dir: &Path) -> Option<u64> {
    fs::metadata(path(dir)).ok().map(|meta| meta.len())
}

/// 删除缓存文件（文件不存在视为成功）。
pub fn clear(dir: &Path) -> anyhow::Result<()> {
    let file = path(dir);
    match fs::remove_file(&file) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(anyhow::anyhow!(
            "删除新闻缓存 {} 失败：{err}",
            file.display()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 独立的测试缓存目录。
    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "classtools-news-cache-{}-{}",
            name,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    /// 测试用缓存条目。
    fn sample_entry() -> CacheEntry {
        CacheEntry {
            fetched_at: "2026-12-20T08:30:00+08:00".to_string(),
            data: NewsData {
                date: "2026-12-20".to_string(),
                news: vec!["第一条".to_string(), "第二条".to_string()],
                tip: "每日提示".to_string(),
                day_of_week: "星期日".to_string(),
                lunar_date: "丙午年十一月十二".to_string(),
                link: "https://example.com/news".to_string(),
                api_updated: "2026-12-20T08:00:05+08:00".to_string(),
            },
        }
    }

    #[test]
    fn save_creates_directory_and_roundtrips() {
        let dir = temp_dir("roundtrip");
        assert!(!dir.exists());
        let original = sample_entry();
        save(&dir, &original).expect("写入缓存");

        assert!(path(&dir).is_file(), "缓存文件应存在");
        assert!(!dir.join(TMP_FILE).exists(), "临时文件应已改名");
        assert!(file_size(&dir).is_some_and(|size| size > 0));

        let loaded = load(&dir).expect("读取缓存");
        assert_eq!(loaded, original);
        assert_eq!(
            loaded
                .fetched_local()
                .map(|time| time.format("%H:%M").to_string()),
            Some("08:30".to_string())
        );

        // 再次写入应覆盖旧内容
        let mut updated = original.clone();
        updated.data.news = vec!["只有一条".to_string()];
        save(&dir, &updated).expect("覆盖缓存");
        assert_eq!(load(&dir).expect("读取缓存").data.news.len(), 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_ignores_missing_and_broken_cache() {
        let dir = temp_dir("broken");
        assert_eq!(load(&dir), None, "目录不存在时不报错");

        fs::create_dir_all(&dir).expect("创建目录");
        assert_eq!(load(&dir), None, "文件不存在时不报错");

        fs::write(path(&dir), "{ 这不是 JSON").expect("写入损坏缓存");
        assert_eq!(load(&dir), None, "损坏缓存应被忽略");

        // 结构合法但没有新闻条目时同样忽略
        fs::write(
            path(&dir),
            r#"{ "fetched_at": "2026-12-20T08:30:00+08:00", "data": { "date": "2026-12-20" } }"#,
        )
        .expect("写入空条目缓存");
        assert_eq!(load(&dir), None, "空新闻缓存应被忽略");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn clear_removes_file_and_is_idempotent() {
        let dir = temp_dir("clear");
        assert!(clear(&dir).is_ok(), "文件不存在时视为成功");

        save(&dir, &sample_entry()).expect("写入缓存");
        assert!(path(&dir).is_file());
        assert!(file_size(&dir).is_some());

        clear(&dir).expect("删除缓存");
        assert!(!path(&dir).exists());
        assert_eq!(file_size(&dir), None);
        clear(&dir).expect("重复删除不报错");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_timestamp_is_ignored() {
        let entry = CacheEntry {
            fetched_at: "昨天".to_string(),
            ..sample_entry()
        };
        assert_eq!(entry.fetched_local(), None);
    }
}
