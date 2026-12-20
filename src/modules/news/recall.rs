//! 小窗随机回顾：过去一年的随机日期选择与已获取日期的内存缓存。
//!
//! 约定：
//! - 随机范围限定为**过去 365 天（不含今天）**：60s 接口只保证近一年内按日期可取，
//!   更早的日期会回退到当天，因此这里不会取到今天或更早的日期；
//! - 内存缓存按插入顺序淘汰，容量固定，避免重复请求同一天的新闻；
//!   随机回顾的数据**不写盘**，磁盘缓存仍只保存“最近一次获取最新新闻”的结果。

use std::collections::{HashMap, VecDeque};

use chrono::{Duration, NaiveDate};

use super::api::NewsData;

/// 随机回顾可取的历史天数（不含今天）。
pub const HISTORY_DAYS: i64 = 365;
/// 内存缓存容量（条）。
pub const CACHE_CAPACITY: usize = 30;

/// 已获取日期的内存缓存（键为 `YYYY-MM-DD`）。
#[derive(Debug)]
pub struct DateCache {
    /// 日期 → 新闻数据。
    entries: HashMap<String, NewsData>,
    /// 插入顺序，用于超容量时淘汰最早的一条。
    order: VecDeque<String>,
    /// 容量上限。
    capacity: usize,
}

impl Default for DateCache {
    fn default() -> Self {
        Self::new(CACHE_CAPACITY)
    }
}

impl DateCache {
    /// 创建指定容量的缓存（容量为 0 时按 1 处理）。
    pub fn new(capacity: usize) -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            capacity: capacity.max(1),
        }
    }

    /// 已缓存的天数。
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// 查询某天的新闻。
    pub fn get(&self, date: &str) -> Option<&NewsData> {
        self.entries.get(date)
    }

    /// 写入某天的新闻；已存在时只更新内容，不占用新的淘汰位置。
    pub fn insert(&mut self, date: String, data: NewsData) {
        if self.entries.insert(date.clone(), data).is_none() {
            self.order.push_back(date);
        }
        while self.entries.len() > self.capacity {
            match self.order.pop_front() {
                Some(oldest) => {
                    self.entries.remove(&oldest);
                }
                None => break,
            }
        }
    }

    /// 清空缓存。
    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }
}

/// 线性同余随机数：仅用于挑选日期，不追求密码学质量。
#[derive(Debug, Clone)]
pub struct Rng {
    /// 内部状态。
    state: u64,
}

impl Default for Rng {
    fn default() -> Self {
        Self::from_entropy()
    }
}

impl Rng {
    /// 用固定种子创建（测试用）。
    pub fn from_seed(seed: u64) -> Self {
        Self {
            state: seed.wrapping_add(0x9E37_79B9_7F4A_7C15),
        }
    }

    /// 用当前时间的纳秒数作为种子。
    pub fn from_entropy() -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos() as u64)
            .unwrap_or(0x2545_F491_4F6C_DD1D);
        Self::from_seed(nanos)
    }

    /// 下一个 64 位随机数（splitmix64）。
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut value = self.state;
        value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        value ^ (value >> 31)
    }

    /// `[0, bound)` 内的随机数；`bound` 为 0 时返回 0。
    pub fn below(&mut self, bound: u64) -> u64 {
        if bound == 0 {
            0
        } else {
            self.next_u64() % bound
        }
    }
}

/// 在过去 [`HISTORY_DAYS`] 天内（不含今天）随机取一个日期。
///
/// `exclude` 为上一次的日期文本，命中时顺延一天，保证连续两轮不重复。
/// 返回 `YYYY-MM-DD`。
pub fn random_date(today: NaiveDate, exclude: Option<&str>, rng: &mut Rng) -> String {
    let mut offset = rng.below(HISTORY_DAYS as u64) as i64 + 1;
    let mut text = (today - Duration::days(offset))
        .format("%Y-%m-%d")
        .to_string();
    if exclude == Some(text.as_str()) {
        // 顺延一天仍在 1..=365 范围内（offset 最大 365 → 1）
        offset = offset % HISTORY_DAYS + 1;
        text = (today - Duration::days(offset))
            .format("%Y-%m-%d")
            .to_string();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(date: &str) -> NewsData {
        NewsData {
            date: date.to_string(),
            news: vec!["示例新闻".to_string()],
            ..NewsData::default()
        }
    }

    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, 21).expect("合法日期")
    }

    #[test]
    fn random_date_stays_in_past_year_and_excludes_today() {
        let today = today();
        let mut rng = Rng::from_seed(2026);
        let earliest = today - Duration::days(HISTORY_DAYS);
        let latest = today - Duration::days(1);

        for _ in 0..500 {
            let text = random_date(today, None, &mut rng);
            let date = NaiveDate::parse_from_str(&text, "%Y-%m-%d").expect("日期格式");
            assert!(date >= earliest && date <= latest, "越界：{text}");
            assert_ne!(date, today, "随机范围不含今天");
        }
    }

    #[test]
    fn random_date_avoids_previous_date() {
        let today = today();
        let mut rng = Rng::from_seed(7);
        let mut last: Option<String> = None;
        for _ in 0..200 {
            let text = random_date(today, last.as_deref(), &mut rng);
            assert_ne!(last.as_deref(), Some(text.as_str()), "连续两轮不应相同");
            last = Some(text);
        }
    }

    #[test]
    fn cache_keeps_recent_entries_and_evicts_in_insert_order() {
        let mut cache = DateCache::new(3);
        assert_eq!(cache.len(), 0);
        assert_eq!(cache.get("2026-01-01"), None);

        for day in 1..=4 {
            let date = format!("2026-01-0{day}");
            cache.insert(date.clone(), sample(&date));
        }
        assert_eq!(cache.len(), 3, "超容量按插入顺序淘汰");
        assert!(cache.get("2026-01-01").is_none(), "最早的一条被淘汰");
        assert!(cache.get("2026-01-04").is_some());

        // 覆盖已存在的日期不会增长
        cache.insert("2026-01-04".to_string(), sample("2026-01-04"));
        assert_eq!(cache.len(), 3);

        cache.clear();
        assert_eq!(cache.len(), 0);
    }

    #[test]
    fn rng_below_respects_bound() {
        let mut rng = Rng::from_seed(1);
        assert_eq!(rng.below(0), 0);
        for _ in 0..100 {
            assert!(rng.below(365) < 365);
        }
    }
}
