//! 内置 `normal` 选择器：随机切换未看过的文章。
//!
//! 行为（与旧版普通选择器一致）：
//! - 启动与配置变更时保持当前文章，避免界面突然换文；
//! - 定时刷新时从“未看过且不是当前篇”的文章中随机取一篇；
//! - 一轮全部看过后清空已看记录重新开始；
//! - 只有一篇文章时始终显示它。

use std::collections::HashSet;

use serde_json::{Value, json};

use crate::core::history::HistoryKind;

use super::{ArticleSelector, SelectReason, SelectRequest, int_field, random_below, unseen_keys};

/// 默认刷新间隔（秒），与旧版一致。
const DEFAULT_REFRESH_SEC: i64 = 300;
/// 刷新间隔下限（秒）。
const MIN_REFRESH_SEC: i64 = 10;
/// 刷新间隔上限（秒）。
const MAX_REFRESH_SEC: i64 = 86_400;

/// 普通选择器（无跨帧状态）。
pub struct NormalSelector;

impl ArticleSelector for NormalSelector {
    fn id(&self) -> &'static str {
        "normal"
    }

    fn name(&self) -> &'static str {
        "普通"
    }

    fn description(&self) -> &'static str {
        "随机切换一文，尽量不重复"
    }

    fn schema(&self) -> Value {
        json!({
            "items": [{
                "key": "refresh_sec",
                "type": "int",
                "label": "刷新时间（秒）",
                "hint": "隔多少秒自动换一篇，范围 10-86400",
                "min": MIN_REFRESH_SEC,
                "max": MAX_REFRESH_SEC,
                "step": 30,
                "default": DEFAULT_REFRESH_SEC
            }]
        })
    }

    fn default_config(&self) -> Value {
        json!({ "refresh_sec": DEFAULT_REFRESH_SEC })
    }

    fn refresh_seconds(&self, config: &Value) -> i64 {
        int_field(config, &["refresh_sec", "refreshSec"])
            .unwrap_or(DEFAULT_REFRESH_SEC)
            .clamp(MIN_REFRESH_SEC, MAX_REFRESH_SEC)
    }

    fn select(&mut self, request: &mut SelectRequest<'_>) -> Option<usize> {
        let count = request.articles.len();
        if count == 0 {
            return None;
        }

        // 启动/保存设置时保持当前文章
        if request.reason != SelectReason::Refresh {
            if let Some(index) = request.current.filter(|index| *index < count) {
                return Some(index);
            }
        }

        Some(pick(request))
    }
}

/// 随机选一篇：优先未看过且不是当前篇，全部看过则清空记录重来。
fn pick(request: &SelectRequest<'_>) -> usize {
    let mut list = candidates(request, false);
    if list.is_empty() {
        // 一轮全部看过：清空记录后重新开始
        if let Err(err) = request.history.clear(HistoryKind::Article) {
            log::warn!("清空一文已看记录失败：{err}");
        }
        list = candidates(request, true);
    }
    if list.is_empty() {
        return 0;
    }
    list[random_below(list.len())]
}

/// 候选下标：排除当前篇（文章多于一篇时）与已看文章。
fn candidates(request: &SelectRequest<'_>, ignore_seen: bool) -> Vec<usize> {
    let count = request.articles.len();
    let unseen: HashSet<String> = if ignore_seen {
        HashSet::new()
    } else {
        unseen_keys(&*request.history, request.articles)
    };

    (0..count)
        .filter(|index| {
            if count > 1 && Some(*index) == request.current {
                return false;
            }
            let Some(key) = request.keys.get(*index) else {
                return false;
            };
            ignore_seen || unseen.contains(key)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::history::History;
    use crate::core::paths::Paths;
    use chrono::NaiveDate;
    use std::fs;

    fn temp_paths(name: &str) -> Paths {
        let root = std::env::temp_dir().join(format!(
            "classtools-article-normal-{}-{}",
            name,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("创建测试目录");
        let paths = Paths::at(root);
        paths.ensure_all().expect("创建运行目录");
        paths
    }

    /// 构造一次选择请求所需的数据。
    struct Fixture {
        paths: Paths,
        history: History,
        articles: Vec<String>,
        keys: Vec<String>,
    }

    impl Fixture {
        fn new(name: &str, texts: &[&str]) -> Self {
            let paths = temp_paths(name);
            let history = History::new(paths.clone());
            let articles: Vec<String> = texts.iter().map(|text| (*text).to_string()).collect();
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
            selector: &mut NormalSelector,
            config: &Value,
            current: Option<usize>,
            reason: SelectReason,
        ) -> Option<usize> {
            let mut request = SelectRequest {
                articles: &self.articles,
                keys: &self.keys,
                history: &mut self.history,
                paths: &self.paths,
                config,
                current,
                reason,
                today: NaiveDate::from_ymd_opt(2026, 12, 21).expect("合法日期"),
            };
            selector.select(&mut request)
        }
    }

    #[test]
    fn keeps_current_on_startup_and_config() {
        let mut fixture = Fixture::new("keep", &["甲", "乙", "丙"]);
        let mut selector = NormalSelector;
        let config = selector.default_config();

        assert_eq!(
            fixture.select(&mut selector, &config, Some(1), SelectReason::Startup),
            Some(1)
        );
        assert_eq!(
            fixture.select(&mut selector, &config, Some(2), SelectReason::Config),
            Some(2)
        );
        // 保持当前篇不会写入已看记录
        assert_eq!(fixture.history.seen_count(HistoryKind::Article), 0);
    }

    #[test]
    fn prefers_unseen_on_refresh() {
        let mut fixture = Fixture::new("unseen", &["甲", "乙", "丙"]);
        fixture
            .history
            .mark_seen(HistoryKind::Article, "甲")
            .expect("标记");
        fixture
            .history
            .mark_seen(HistoryKind::Article, "乙")
            .expect("标记");

        let mut selector = NormalSelector;
        let config = selector.default_config();
        assert_eq!(
            fixture.select(&mut selector, &config, Some(0), SelectReason::Refresh),
            Some(2),
            "只有丙未看过"
        );
    }

    #[test]
    fn clears_history_after_full_round() {
        let mut fixture = Fixture::new("reset", &["甲", "乙"]);
        fixture
            .history
            .mark_seen(HistoryKind::Article, "甲")
            .expect("标记");
        fixture
            .history
            .mark_seen(HistoryKind::Article, "乙")
            .expect("标记");
        assert_eq!(fixture.history.seen_count(HistoryKind::Article), 2);

        let mut selector = NormalSelector;
        let config = selector.default_config();
        let picked = fixture.select(&mut selector, &config, Some(0), SelectReason::Refresh);
        assert!(picked.is_some());
        assert_eq!(
            fixture.history.seen_count(HistoryKind::Article),
            0,
            "一轮看完后应清空记录"
        );
    }

    #[test]
    fn refresh_avoids_repeating_current() {
        let mut fixture = Fixture::new("repeat", &["甲", "乙"]);
        let mut selector = NormalSelector;
        let config = selector.default_config();
        assert_eq!(
            fixture.select(&mut selector, &config, Some(0), SelectReason::Refresh),
            Some(1)
        );
        assert_eq!(
            fixture.select(&mut selector, &config, Some(1), SelectReason::Refresh),
            Some(0)
        );
    }

    #[test]
    fn single_article_is_always_shown() {
        let mut fixture = Fixture::new("single", &["唯一"]);
        let mut selector = NormalSelector;
        let config = selector.default_config();
        assert_eq!(
            fixture.select(&mut selector, &config, Some(0), SelectReason::Refresh),
            Some(0)
        );
        assert_eq!(
            fixture.select(&mut selector, &config, None, SelectReason::Startup),
            Some(0)
        );
    }

    #[test]
    fn empty_pool_returns_none() {
        let mut fixture = Fixture::new("empty", &[]);
        let mut selector = NormalSelector;
        let config = selector.default_config();
        assert_eq!(
            fixture.select(&mut selector, &config, None, SelectReason::Startup),
            None
        );
    }

    #[test]
    fn refresh_seconds_reads_new_and_legacy_keys() {
        let selector = NormalSelector;
        assert_eq!(selector.refresh_seconds(&json!({ "refresh_sec": 45 })), 45);
        assert_eq!(selector.refresh_seconds(&json!({ "refreshSec": 120 })), 120);
        assert_eq!(selector.refresh_seconds(&json!({})), DEFAULT_REFRESH_SEC);
        assert_eq!(selector.refresh_seconds(&json!({ "refresh_sec": 0 })), 10);
        assert_eq!(
            selector.refresh_seconds(&json!({ "refresh_sec": 999_999 })),
            MAX_REFRESH_SEC
        );
    }
}
