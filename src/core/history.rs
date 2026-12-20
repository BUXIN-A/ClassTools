//! 历史记录（已看记录）服务。
//!
//! 去重键为文本去除全部空白后按 UTF-8 计算的 FNV-1a 64 哈希（十六进制），
//! 因此仅空白差异的文本视为同一条记录。记录文件每行一个键：
//!
//! ```text
//! temp\countdown\hitokoto_local.txt    本地一言
//! temp\countdown\hitokoto_network.txt  网络一言
//! temp\article\seen.txt                一文
//! ```

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;

use super::config::TempConfig;
use super::paths::Paths;

/// FNV-1a 64 位偏移基。
const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
/// FNV-1a 64 位质数。
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// 记录类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryKind {
    /// 本地一言。
    LocalHitokoto,
    /// 网络一言。
    NetworkHitokoto,
    /// 一文。
    Article,
}

impl HistoryKind {
    /// 记录文件所在的临时子目录与文件名。
    fn location(self) -> (&'static str, &'static str) {
        match self {
            Self::LocalHitokoto => ("countdown", "hitokoto_local.txt"),
            Self::NetworkHitokoto => ("countdown", "hitokoto_network.txt"),
            Self::Article => ("article", "seen.txt"),
        }
    }

    /// 是否属于一文记录（决定使用一文还是一言的上限配置）。
    fn is_article(self) -> bool {
        matches!(self, Self::Article)
    }

    /// 全部记录类型。
    pub const ALL: [Self; 3] = [Self::LocalHitokoto, Self::NetworkHitokoto, Self::Article];
}

/// 历史记录服务。
#[derive(Clone, Debug)]
pub struct History {
    paths: Paths,
}

impl History {
    /// 基于路径服务创建。
    pub fn new(paths: Paths) -> Self {
        Self { paths }
    }

    /// 文本的稳定去重键（去空白后的 FNV-1a 64，十六进制小写）。
    pub fn key_of_text(text: &str) -> String {
        let mut hash = FNV_OFFSET_BASIS;
        for byte in text
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .collect::<String>()
            .as_bytes()
        {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(FNV_PRIME);
        }
        format!("{hash:016x}")
    }

    /// 记录文件路径。
    pub fn path_of(&self, kind: HistoryKind) -> PathBuf {
        let (dir, file) = kind.location();
        self.paths.temp_sub(dir).join(file)
    }

    /// 是否已看过该文本。
    pub fn is_seen(&self, kind: HistoryKind, text: &str) -> bool {
        let key = Self::key_of_text(text);
        self.read_keys(kind).iter().any(|item| item == &key)
    }

    /// 标记为已看过（重复标记不会产生重复记录）。
    pub fn mark_seen(&self, kind: HistoryKind, text: &str) -> anyhow::Result<()> {
        if self.is_seen(kind, text) {
            return Ok(());
        }
        let path = self.path_of(kind);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| anyhow::anyhow!("创建目录 {} 失败：{err}", parent.display()))?;
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|err| anyhow::anyhow!("打开记录文件 {} 失败：{err}", path.display()))?;
        writeln!(file, "{}", Self::key_of_text(text))
            .map_err(|err| anyhow::anyhow!("写入记录文件 {} 失败：{err}", path.display()))
    }

    /// 清空某类记录。
    pub fn clear(&self, kind: HistoryKind) -> anyhow::Result<()> {
        let path = self.path_of(kind);
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(anyhow::anyhow!(
                "删除记录文件 {} 失败：{err}",
                path.display()
            )),
        }
    }

    /// 记录条数。
    pub fn seen_count(&self, kind: HistoryKind) -> usize {
        self.read_keys(kind)
            .into_iter()
            .collect::<HashSet<_>>()
            .len()
    }

    /// 记录文件大小（字节）。
    pub fn file_bytes(&self, kind: HistoryKind) -> u64 {
        fs::metadata(self.path_of(kind))
            .map(|meta| meta.len())
            .unwrap_or(0)
    }

    /// 从候选文本中挑选未看过的项，保持原顺序且不重复。
    pub fn collect_unseen(&self, kind: HistoryKind, texts: &[String]) -> Vec<String> {
        let seen: HashSet<String> = self.read_keys(kind).into_iter().collect();
        let mut picked: HashSet<String> = HashSet::new();
        let mut result = Vec::new();
        for text in texts {
            let key = Self::key_of_text(text);
            if seen.contains(&key) || !picked.insert(key) {
                continue;
            }
            result.push(text.clone());
        }
        result
    }

    /// 按临时数据配置清理记录：按项数或文件大小判断，超限后清空或删除最早 N 项。
    pub fn apply_policy(&self, config: &TempConfig) -> anyhow::Result<()> {
        for kind in HistoryKind::ALL {
            let path = self.path_of(kind);
            if !path.is_file() {
                continue;
            }
            let article = kind.is_article();
            let over_limit = match config.count_limit(article) {
                Some(limit) => self.seen_count(kind) as u64 > limit,
                None => match config.size_limit(article) {
                    Some(limit) => self.file_bytes(kind) > limit,
                    None => false,
                },
            };
            if !over_limit {
                continue;
            }

            if config.trim_mode == "oldest" {
                let mut keys = self.read_keys(kind);
                let drop = (config.trim_count as usize).min(keys.len());
                keys.drain(..drop);
                log::info!(
                    "历史记录 {} 超出上限，已删除最早 {} 项",
                    path.display(),
                    drop
                );
                self.rewrite(kind, &keys)?;
            } else {
                log::info!("历史记录 {} 超出上限，已清空", path.display());
                self.rewrite(kind, &[])?;
            }
        }
        Ok(())
    }

    /// 读取记录键（忽略空行）。
    fn read_keys(&self, kind: HistoryKind) -> Vec<String> {
        fs::read_to_string(self.path_of(kind))
            .map(|text| {
                text.lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// 用给定的键覆盖记录文件。
    fn rewrite(&self, kind: HistoryKind, keys: &[String]) -> anyhow::Result<()> {
        let path = self.path_of(kind);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| anyhow::anyhow!("创建目录 {} 失败：{err}", parent.display()))?;
        }
        let mut text = keys.join("\n");
        if !text.is_empty() {
            text.push('\n');
        }
        fs::write(&path, text)
            .map_err(|err| anyhow::anyhow!("写入记录文件 {} 失败：{err}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_history(name: &str) -> History {
        let root = std::env::temp_dir().join(format!(
            "classtools-history-{}-{}",
            name,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("创建测试目录");
        History::new(Paths::at(root))
    }

    #[test]
    fn hash_matches_fnv1a_reference() {
        assert_eq!(History::key_of_text("a"), "af63dc4c8601ec8c");
        assert_eq!(History::key_of_text("abc"), "e71fa2190541574b");
    }

    #[test]
    fn hash_ignores_all_whitespace() {
        let base = History::key_of_text("春眠不觉晓");
        assert_eq!(base, History::key_of_text("春眠 不觉晓"));
        assert_eq!(base, History::key_of_text("  春眠\n\t不觉 晓 \r\n"));
        assert_eq!(base.len(), 16);
        assert_ne!(base, History::key_of_text("春眠不觉晓。"));
    }

    #[test]
    fn mark_seen_deduplicates() {
        let history = temp_history("dedupe");
        let text = "山有木兮木有枝";
        history.mark_seen(HistoryKind::Article, text).expect("标记");
        history
            .mark_seen(HistoryKind::Article, text)
            .expect("重复标记");
        history
            .mark_seen(HistoryKind::Article, "  山有木兮木有枝 ")
            .expect("空白差异标记");

        assert_eq!(history.seen_count(HistoryKind::Article), 1);
        assert!(history.is_seen(HistoryKind::Article, text));
        assert!(!history.is_seen(HistoryKind::LocalHitokoto, text));
        assert!(history.file_bytes(HistoryKind::Article) > 0);
    }

    #[test]
    fn collect_unseen_skips_seen_and_duplicates() {
        let history = temp_history("unseen");
        history
            .mark_seen(HistoryKind::Article, "第一篇")
            .expect("标记");

        let pool: Vec<String> = ["第一篇", "第二篇", "第二篇 ", "第三篇"]
            .iter()
            .map(|text| (*text).to_string())
            .collect();
        let unseen = history.collect_unseen(HistoryKind::Article, &pool);
        assert_eq!(unseen, vec!["第二篇".to_string(), "第三篇".to_string()]);
    }

    #[test]
    fn clear_removes_records() {
        let history = temp_history("clear");
        history
            .mark_seen(HistoryKind::NetworkHitokoto, "句子")
            .expect("标记");
        assert_eq!(history.seen_count(HistoryKind::NetworkHitokoto), 1);
        history.clear(HistoryKind::NetworkHitokoto).expect("清空");
        assert_eq!(history.seen_count(HistoryKind::NetworkHitokoto), 0);
        // 重复清空不应报错
        history
            .clear(HistoryKind::NetworkHitokoto)
            .expect("重复清空");
    }

    #[test]
    fn policy_trims_by_count() {
        let history = temp_history("policy-count");
        for index in 0..5 {
            history
                .mark_seen(HistoryKind::Article, &format!("第{index}篇"))
                .expect("标记");
        }
        let config = TempConfig {
            cleanup_mode: "count".to_string(),
            article_limit: 3,
            trim_mode: "oldest".to_string(),
            trim_count: 2,
            ..TempConfig::default()
        };
        history.apply_policy(&config).expect("清理");
        assert_eq!(history.seen_count(HistoryKind::Article), 3);
        assert!(!history.is_seen(HistoryKind::Article, "第0篇"));

        // 清空模式
        let config = TempConfig {
            cleanup_mode: "count".to_string(),
            article_limit: 1,
            trim_mode: "clear".to_string(),
            ..TempConfig::default()
        };
        history.apply_policy(&config).expect("清空");
        assert_eq!(history.seen_count(HistoryKind::Article), 0);
    }

    #[test]
    fn policy_trims_by_size() {
        let history = temp_history("policy-size");
        let path = history.path_of(HistoryKind::Article);
        fs::create_dir_all(path.parent().expect("父目录")).expect("创建目录");
        // 构造约 1.6MB 的记录文件，超过 1MB 上限
        let line = "a".repeat(1000);
        let content = format!("{line}\n").repeat(1600);
        fs::write(&path, content).expect("写入大文件");
        assert!(history.file_bytes(HistoryKind::Article) > 1024 * 1024);

        let config = TempConfig {
            cleanup_mode: "size".to_string(),
            size_unit: "MB".to_string(),
            article_limit: 1,
            trim_mode: "clear".to_string(),
            ..TempConfig::default()
        };
        history.apply_policy(&config).expect("清理");
        assert_eq!(history.file_bytes(HistoryKind::Article), 0);
    }

    #[test]
    fn policy_keeps_small_records() {
        let history = temp_history("policy-keep");
        history
            .mark_seen(HistoryKind::LocalHitokoto, "短句")
            .expect("标记");
        history.apply_policy(&TempConfig::default()).expect("清理");
        assert_eq!(history.seen_count(HistoryKind::LocalHitokoto), 1);
    }
}
