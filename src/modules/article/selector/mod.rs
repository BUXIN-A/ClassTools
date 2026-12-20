//! 一文选择器：内置 `normal`（随机）与 `week`（星期时段）。
//!
//! 选择器只负责“选哪一篇”，文章池、已看记录与窗口绘制仍由模块维护；
//! 各选择器的配置项由 [`ArticleSelector::schema`] 描述，
//! 管理器设置页通过 `ui::schema` 自动生成表单，新增选择器无需改动界面代码。
//!
//! [`SelectReason`] 的语义与旧版 DLL ABI 的 `ARTICLE_SELECT_*` 一致：
//! 启动与配置变更时尽量保持当前文章，只有定时刷新才主动换文。

mod normal;
mod week;

use std::collections::HashSet;

use chrono::NaiveDate;
use serde_json::Value;

use crate::core::history::{History, HistoryKind};
use crate::core::paths::Paths;

pub use normal::NormalSelector;
pub use week::WeekSelector;

/// 选择原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectReason {
    /// 模块启动（对应旧版 0）。
    Startup,
    /// 配置或选择器变化（对应旧版 1）。
    Config,
    /// 定时刷新（对应旧版 2）。
    Refresh,
}

/// 一次选择请求的全部输入。
pub struct SelectRequest<'a> {
    /// 文章正文（与 `keys` 一一对应）。
    pub articles: &'a [String],
    /// 文章稳定键。
    pub keys: &'a [String],
    /// 已看记录服务。
    pub history: &'a mut History,
    /// 路径服务（临时目录用于保存选择器状态）。
    pub paths: &'a Paths,
    /// 当前选择器配置。
    pub config: &'a Value,
    /// 当前显示的文章下标。
    pub current: Option<usize>,
    /// 选择原因。
    pub reason: SelectReason,
    /// 注入的本地日期，便于测试且避免选择器自行读取系统时间。
    pub today: NaiveDate,
}

/// 一文选择器接口。
pub trait ArticleSelector {
    /// 选择器 id（配置键）。
    fn id(&self) -> &'static str;
    /// 设置页显示名。
    fn name(&self) -> &'static str;
    /// 一句话说明。
    fn description(&self) -> &'static str;
    /// 配置表单 schema（`ui::schema::schema_form` 消费）。
    fn schema(&self) -> Value;
    /// 默认配置（配置缺失时写入）。
    fn default_config(&self) -> Value;
    /// 自动刷新间隔（秒）；小于等于 0 表示不参与定时刷新，只在跨天检查时重新判断。
    fn refresh_seconds(&self, _config: &Value) -> i64 {
        0
    }
    /// 配置合法性提示（设置页展示，非致命）。
    fn warning(&self, _config: &Value) -> Option<String> {
        None
    }
    /// 选择一篇；返回 `None` 表示当前不应显示一文（例如星期时段之外）。
    fn select(&mut self, request: &mut SelectRequest<'_>) -> Option<usize>;
}

/// 选择器元数据（导航与下拉框显示名）。
pub struct SelectorMeta {
    /// 选择器 id。
    pub id: &'static str,
    /// 显示名。
    pub name: &'static str,
}

/// 全部内置选择器（顺序即下拉顺序）。
pub const SELECTORS: [SelectorMeta; 2] = [
    SelectorMeta {
        id: "normal",
        name: "普通",
    },
    SelectorMeta {
        id: "week",
        name: "星期时段",
    },
];

/// 是否为已知选择器 id。
pub fn known(id: &str) -> bool {
    SELECTORS.iter().any(|meta| meta.id == id)
}

/// 按 id 创建选择器实例；未知 id 回退 `normal`。
pub fn create(id: &str) -> Box<dyn ArticleSelector> {
    match id {
        "week" => Box::new(WeekSelector),
        "normal" => Box::new(NormalSelector),
        other => {
            log::warn!("未知一文选择器“{other}”，已回退 normal");
            Box::new(NormalSelector)
        }
    }
}

/// 未知 id 的默认配置查询（配置补齐时使用）。
pub fn default_config_of(id: &str) -> Value {
    create(id).default_config()
}

/// 未看过的文章稳定键集合（单次读取记录文件，避免逐篇查询）。
pub(crate) fn unseen_keys(history: &History, articles: &[String]) -> HashSet<String> {
    history
        .collect_unseen(HistoryKind::Article, articles)
        .iter()
        .map(|text| History::key_of_text(text))
        .collect()
}

/// 读取整数字段：支持多个候选键名（新版蛇形 + 旧版驼峰）与浮点写法。
pub(crate) fn int_field(config: &Value, keys: &[&str]) -> Option<i64> {
    for key in keys {
        let Some(value) = config.get(*key) else {
            continue;
        };
        if let Some(number) = value.as_i64() {
            return Some(number);
        }
        if let Some(number) = value.as_u64() {
            return Some(number as i64);
        }
        if let Some(number) = value.as_f64() {
            return Some(number as i64);
        }
    }
    None
}

/// 简单随机数（xorshift64*，避免引入额外依赖），返回 `[0, bound)`。
pub(crate) fn random_below(bound: usize) -> usize {
    use std::sync::atomic::{AtomicU64, Ordering};
    static STATE: AtomicU64 = AtomicU64::new(0);
    if bound <= 1 {
        return 0;
    }
    let mut state = STATE.load(Ordering::Relaxed);
    if state == 0 {
        state = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos() as u64)
            .unwrap_or(0x9E37_79B9_7F4A_7C15)
            | 1;
    }
    state ^= state << 13;
    state ^= state >> 7;
    state ^= state << 17;
    STATE.store(state, Ordering::Relaxed);
    (state % bound as u64) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_falls_back_to_normal() {
        assert_eq!(create("normal").id(), "normal");
        assert_eq!(create("week").id(), "week");
        assert_eq!(create("third-party").id(), "normal", "未知 id 回退 normal");
        assert!(known("week"));
        assert!(!known("third-party"));
        assert_eq!(SELECTORS.len(), 2);
    }

    #[test]
    fn default_configs_follow_schema() {
        let normal = create("normal");
        assert_eq!(normal.refresh_seconds(&normal.default_config()), 300);
        assert_eq!(default_config_of("normal")["refresh_sec"], 300);

        let week = create("week");
        assert_eq!(week.refresh_seconds(&week.default_config()), 0);
        assert_eq!(
            default_config_of("week")["ranges"].as_array().map(Vec::len),
            Some(2)
        );
    }

    #[test]
    fn random_below_stays_in_range() {
        for _ in 0..64 {
            assert_eq!(random_below(1), 0);
            assert!(random_below(7) < 7);
        }
    }
}
