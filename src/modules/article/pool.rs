//! 一文文章池：读取 `data\article\*.txt`，空行分隔文章。
//!
//! 约定：
//! - 文件为 UTF-8（自动去 BOM），单个文件上限 1MB，按文件名排序读取；
//! - 空行分隔文章，每段去除首尾空白，空段忽略；
//! - 为兼容旧版数据，单独一行 `/*/` 同样视为文章分隔（默认文件沿用该写法）；
//! - 目录内没有任何 `.txt` 时生成 `default.txt` 后重新读取；
//! - 每篇文章的稳定键使用 [`History::key_of_text`]，用于已看记录与选择器状态文件。

use std::fs;
use std::path::{Path, PathBuf};

use crate::core::history::History;
use crate::core::paths::Paths;

/// 单个文件读取上限（1MB，与旧版一致）。
const MAX_FILE_BYTES: u64 = 1024 * 1024;
/// 目录为空时生成的默认文件名。
const DEFAULT_FILE: &str = "default.txt";
/// 旧版分隔行（单独一行 `/*/`），默认文件沿用该写法并兼容旧数据。
const LEGACY_SEPARATOR: &str = "/*/";

/// 默认文章一（与旧版默认文章文本一致）。
const DEFAULT_FIRST: &str = "《破土》
你见过竹子的生长吗？
前四年，它只露出地面三厘米。可它的根，已在黑暗中延伸了数百平方米。第五年，它疯狂生长，六周便能蹿到十五米。
有人以为那是奇迹，却不知那沉默的四年，它从未停止过扎根。
你现在的日子，或许正是那三厘米。背单词时似乎永远记不住的词汇，深夜里反复演算却仍会出错的习题，工作上那些重复又琐碎的积累……看起来毫无长进，其实每一寸努力都在向下延伸。
别急着看见结果。树根从不向天空炫耀深度，竹节也从不催促春天。
所有看起来的“突然逆袭”，都是“蓄谋已久”的厚积薄发。你此刻的每一次咬牙，都在为未来的拔节积蓄力量。
再坚持一下吧。地下的根扎够了，破土而出，就只是时间的事。";

/// 默认文章二。
const DEFAULT_SECOND: &str = "《慢一点，但别停》
学习和工作，都像一场长跑。你不必一开始就冲得最快，但要学会每天向前一点。今天多读十页书，多练一道题，多复盘一次工作，都是在为未来攒底气。
遇到难题，别急着否定自己，先把它拆小；遇到失败，别只顾沮丧，先记录原因。别等状态好了才行动，很多时候，是行动带来了状态。
和昨天的自己比，不和别人的高光比。把目标写下来，把任务做到底。你现在的坚持，也许暂时看不见结果，但会在某一天连成台阶，托你走向更高的地方。慢一点没关系，别停就好。";

/// 默认文章池文件内容（两篇之间用旧版分隔行分隔）。
pub fn default_text() -> String {
    format!("{DEFAULT_FIRST}\n{LEGACY_SEPARATOR}\n{DEFAULT_SECOND}\n")
}

/// 文章池：文章正文与对应的稳定键一一对应。
#[derive(Debug, Default, Clone)]
pub struct ArticlePool {
    articles: Vec<String>,
    keys: Vec<String>,
}

impl ArticlePool {
    /// 读取文章池：目录为空时先写入默认文件再重新读取。
    pub fn load(paths: &Paths) -> Self {
        let dir = paths.data_sub("article");
        if let Err(err) = fs::create_dir_all(&dir) {
            log::warn!("创建一文目录 {} 失败：{err}", dir.display());
            return Self::default();
        }

        let mut files = txt_files(&dir);
        if files.is_empty() {
            write_default_file(&dir);
            files = txt_files(&dir);
        }

        let mut articles = Vec::new();
        for file in &files {
            let size = fs::metadata(file).map(|meta| meta.len()).unwrap_or(0);
            if size > MAX_FILE_BYTES {
                log::warn!(
                    "一文文件 {} 超过 1MB（{size} 字节），已跳过",
                    file.display()
                );
                continue;
            }
            let bytes = match fs::read(file) {
                Ok(bytes) => bytes,
                Err(err) => {
                    log::warn!("读取一文文件 {} 失败：{err}", file.display());
                    continue;
                }
            };
            let content = String::from_utf8_lossy(&bytes);
            let content = content.strip_prefix('\u{feff}').unwrap_or(&content);
            articles.extend(split_articles(content));
        }

        let keys = articles
            .iter()
            .map(|article| History::key_of_text(article))
            .collect();
        log::info!(
            "一文文章池已加载：{} 个文件，{} 篇文章",
            files.len(),
            articles.len()
        );
        Self { articles, keys }
    }

    /// 全部文章（顺序与 [`Self::keys`] 一致）。
    pub fn articles(&self) -> &[String] {
        &self.articles
    }

    /// 全部文章的稳定键。
    pub fn keys(&self) -> &[String] {
        &self.keys
    }

    /// 文章数量。
    pub fn len(&self) -> usize {
        self.articles.len()
    }

    /// 是否没有文章。
    pub fn is_empty(&self) -> bool {
        self.articles.is_empty()
    }

    /// 取第 `index` 篇文章。
    pub fn article(&self, index: usize) -> Option<&str> {
        self.articles.get(index).map(String::as_str)
    }
}

/// 按空行分段：每段去除首尾空白，忽略空段；单独一行 `/*/` 也视为分隔。
pub fn split_articles(text: &str) -> Vec<String> {
    let mut articles = Vec::new();
    let mut lines: Vec<&str> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed == LEGACY_SEPARATOR {
            push_block(&mut articles, &mut lines);
        } else {
            lines.push(line);
        }
    }
    push_block(&mut articles, &mut lines);
    articles
}

/// 把当前累积的行合并为一篇文章并清空缓冲。
fn push_block(articles: &mut Vec<String>, lines: &mut Vec<&str>) {
    if lines.is_empty() {
        return;
    }
    let block = lines.join("\n");
    let trimmed = block.trim();
    if !trimmed.is_empty() {
        articles.push(trimmed.to_string());
    }
    lines.clear();
}

/// 目录下全部 `.txt`（按文件名排序）。
fn txt_files(dir: &Path) -> Vec<PathBuf> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) => {
            log::warn!("读取一文目录 {} 失败：{err}", dir.display());
            return Vec::new();
        }
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("txt"))
        })
        .collect();
    files.sort();
    files
}

/// 写入默认文章文件 `default.txt`。
fn write_default_file(dir: &Path) {
    let path = dir.join(DEFAULT_FILE);
    if let Err(err) = fs::write(&path, default_text().as_bytes()) {
        log::warn!("写入默认一文文件 {} 失败：{err}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_paths(name: &str) -> Paths {
        let root = std::env::temp_dir().join(format!(
            "classtools-article-pool-{}-{}",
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
    fn splits_on_blank_lines() {
        let text = "第一篇文章\n第二行\n\n第二篇文章\n\n\n第三篇\n";
        assert_eq!(
            split_articles(text),
            vec!["第一篇文章\n第二行", "第二篇文章", "第三篇"]
        );
    }

    #[test]
    fn empty_text_has_no_articles() {
        assert!(split_articles("").is_empty());
        assert!(split_articles("\n\n  \n\t\n").is_empty());
    }

    #[test]
    fn trims_blocks_and_ignores_blank_padding() {
        let text = "\n   \n  甲\n  乙  \n\n   \n 丙 \n";
        assert_eq!(split_articles(text), vec!["甲\n  乙", "丙"]);
    }

    #[test]
    fn splits_on_legacy_separator() {
        let text = "甲\n乙\n/*/\n丙\n";
        assert_eq!(split_articles(text), vec!["甲\n乙", "丙"]);
        assert!(default_text().contains("/*/"), "默认文件沿用旧版分隔行");
    }

    #[test]
    fn empty_directory_generates_default_file() {
        let paths = temp_paths("default");
        let pool = ArticlePool::load(&paths);
        assert_eq!(pool.len(), 2, "默认文件包含两篇文章");
        assert!(paths.data_sub("article").join("default.txt").is_file());
        assert!(pool.articles()[0].starts_with("《破土》"));
        assert!(pool.articles()[1].starts_with("《慢一点，但别停》"));
    }

    #[test]
    fn article_keys_match_history_hash() {
        let pool_text = "甲文\n\n乙文";
        let articles = split_articles(pool_text);
        let keys: Vec<String> = articles
            .iter()
            .map(|text| History::key_of_text(text))
            .collect();
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[0], History::key_of_text("甲文"));
        assert_ne!(keys[0], keys[1]);
    }

    #[test]
    fn loads_sorted_files_and_strips_bom() {
        let paths = temp_paths("sorted");
        let dir = paths.data_sub("article");
        fs::write(dir.join("b.txt"), "乙文\n").expect("写入");
        fs::write(dir.join("a.txt"), "\u{feff}甲文\r\n").expect("写入");
        // 非 txt 文件被忽略
        fs::write(dir.join("ignore.md"), "不应出现\n").expect("写入");

        let pool = ArticlePool::load(&paths);
        assert_eq!(pool.articles(), ["甲文", "乙文"]);
        assert_eq!(pool.article(1), Some("乙文"));
        assert!(!pool.is_empty());
    }
}
