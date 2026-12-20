//! 候选池构建、过滤与抽取算法（纯函数，便于单元测试）。
//!
//! 规则：
//! - 分类过滤按维度独立判断：某维度的勾选集合为空表示不限制；
//!   勾选后学生在该维度的值必须命中集合，多个维度之间取交集，
//!   学生缺少该维度的值时视为不命中（被排除）。
//! - 非重复模式（`allow_repeat = false`）排除当前数据源已抽取的 id；
//! - 单次抽取内部不重复（即使允许重复抽取，一次也不会抽到同一人两次），
//!   抽取数量受候选池大小限制，不足时返回全部候选。
//!
//! 随机数使用本地 xorshift64*，避免引入额外依赖；[`Rng::new`] 支持注入种子，
//! 保证测试可复现。

use std::collections::{BTreeMap, HashSet};

use super::data::Student;

/// xorshift64* 的默认种子（种子为 0 时使用）。
const DEFAULT_SEED: u64 = 0x9E37_79B9_7F4A_7C15;

/// 本地小型伪随机数生成器（xorshift64*）。
pub struct Rng {
    /// 内部状态，保证非零。
    state: u64,
}

impl Rng {
    /// 以指定种子创建（种子 0 会被替换为固定值）。
    pub fn new(seed: u64) -> Self {
        Self {
            state: if seed == 0 { DEFAULT_SEED } else { seed },
        }
    }

    /// 以当前时间与进程 id 播种。
    pub fn from_entropy() -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos() as u64)
            .unwrap_or(0);
        Self::new(nanos ^ (u64::from(std::process::id()) << 32) ^ DEFAULT_SEED)
    }

    /// 下一个 64 位随机数。
    fn next_u64(&mut self) -> u64 {
        let mut value = self.state;
        value ^= value >> 12;
        value ^= value << 25;
        value ^= value >> 27;
        self.state = value;
        value.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// `[0, bound)` 内的随机下标；`bound <= 1` 时恒为 0。
    pub fn below(&mut self, bound: usize) -> usize {
        if bound <= 1 {
            return 0;
        }
        (self.next_u64() % bound as u64) as usize
    }

    /// Fisher-Yates 洗牌。
    pub fn shuffle<T>(&mut self, items: &mut [T]) {
        for index in (1..items.len()).rev() {
            let target = self.below(index + 1);
            items.swap(index, target);
        }
    }
}

/// 按分类筛选与非重复记录构建候选池。
pub fn candidates<'a>(
    students: &'a [Student],
    filters: &BTreeMap<String, Vec<String>>,
    drawn: &HashSet<i64>,
    allow_repeat: bool,
) -> Vec<&'a Student> {
    students
        .iter()
        .filter(|student| {
            if !allow_repeat && drawn.contains(&student.id) {
                return false;
            }
            filters.iter().all(|(dimension, selected)| {
                if selected.is_empty() {
                    return true;
                }
                student
                    .categories
                    .get(dimension)
                    .is_some_and(|value| selected.iter().any(|item| item == value))
            })
        })
        .collect()
}

/// 从候选池中抽取 `count` 人：单次不重复，数量不超过候选池大小。
pub fn draw(pool: &[&Student], count: usize, rng: &mut Rng) -> Vec<i64> {
    if pool.is_empty() || count == 0 {
        return Vec::new();
    }
    let mut indices: Vec<usize> = (0..pool.len()).collect();
    rng.shuffle(&mut indices);
    indices
        .into_iter()
        .take(count.min(pool.len()))
        .map(|index| pool[index].id)
        .collect()
}

/// 生成滚动显示用的姓名（允许重复，保持滚动效果）。
pub fn scroll_names(pool: &[&Student], slots: usize, rng: &mut Rng) -> Vec<String> {
    if pool.is_empty() {
        return Vec::new();
    }
    (0..slots)
        .map(|_| pool[rng.below(pool.len())].name.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn student(id: i64, name: &str, categories: &[(&str, &str)]) -> Student {
        Student {
            id,
            name: name.to_string(),
            categories: categories
                .iter()
                .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                .collect(),
        }
    }

    /// 组 1/2/3 各两人，年级混合。
    fn sample() -> Vec<Student> {
        vec![
            student(1, "张三", &[("组", "1"), ("年级", "高一")]),
            student(2, "李四", &[("组", "1"), ("年级", "高二")]),
            student(3, "王五", &[("组", "2"), ("年级", "高一")]),
            student(4, "赵六", &[("组", "3"), ("年级", "高一")]),
            student(5, "孙七", &[("组", "3")]),
        ]
    }

    fn filters(pairs: &[(&str, &[&str])]) -> BTreeMap<String, Vec<String>> {
        pairs
            .iter()
            .map(|(key, values)| {
                (
                    (*key).to_string(),
                    values.iter().map(|value| (*value).to_string()).collect(),
                )
            })
            .collect()
    }

    #[test]
    fn filters_within_dimension_are_union() {
        let students = sample();
        let pool = candidates(
            &students,
            &filters(&[("组", &["1", "3"])]),
            &HashSet::new(),
            true,
        );
        let ids: Vec<i64> = pool.iter().map(|item| item.id).collect();
        assert_eq!(ids, vec![1, 2, 4, 5], "组 = 1 或 3");
    }

    #[test]
    fn filters_between_dimensions_are_intersection() {
        let students = sample();
        let pool = candidates(
            &students,
            &filters(&[("组", &["1", "2"]), ("年级", &["高一"])]),
            &HashSet::new(),
            true,
        );
        let ids: Vec<i64> = pool.iter().map(|item| item.id).collect();
        assert_eq!(ids, vec![1, 3], "同时满足两个维度");
    }

    #[test]
    fn empty_selection_does_not_limit_dimension() {
        let students = sample();
        let pool = candidates(&students, &filters(&[("组", &[])]), &HashSet::new(), true);
        assert_eq!(pool.len(), students.len(), "空集合视为不限制");
    }

    #[test]
    fn missing_dimension_value_is_excluded() {
        let students = sample();
        let pool = candidates(
            &students,
            &filters(&[("年级", &["高一"])]),
            &HashSet::new(),
            true,
        );
        let ids: Vec<i64> = pool.iter().map(|item| item.id).collect();
        assert_eq!(ids, vec![1, 3, 4], "缺少年级的学生被排除");
    }

    #[test]
    fn non_repeat_excludes_drawn_ids() {
        let students = sample();
        let drawn: HashSet<i64> = [1, 5].into_iter().collect();
        let pool = candidates(&students, &BTreeMap::new(), &drawn, false);
        let ids: Vec<i64> = pool.iter().map(|item| item.id).collect();
        assert_eq!(ids, vec![2, 3, 4]);

        let pool = candidates(&students, &BTreeMap::new(), &drawn, true);
        assert_eq!(pool.len(), 5, "允许重复时不排除已抽取");
    }

    #[test]
    fn draw_is_limited_by_pool_size() {
        let students = sample();
        let pool: Vec<&Student> = students.iter().take(2).collect();
        let mut rng = Rng::new(7);
        let ids = draw(&pool, 5, &mut rng);
        assert_eq!(ids.len(), 2, "候选不足时返回实际抽取数量");
        assert!(draw(&pool, 0, &mut rng).is_empty());
        assert!(draw(&[], 3, &mut rng).is_empty());
    }

    #[test]
    fn single_draw_never_repeats() {
        let students = sample();
        let pool: Vec<&Student> = students.iter().collect();
        for seed in 0..16 {
            let mut rng = Rng::new(seed);
            let ids = draw(&pool, 5, &mut rng);
            let unique: HashSet<i64> = ids.iter().copied().collect();
            assert_eq!(unique.len(), ids.len(), "单次抽取内部不重复");
        }
    }

    #[test]
    fn same_seed_reproduces_result() {
        let students = sample();
        let pool: Vec<&Student> = students.iter().collect();
        let first = draw(&pool, 3, &mut Rng::new(42));
        let second = draw(&pool, 3, &mut Rng::new(42));
        assert_eq!(first, second, "相同种子应得到相同结果");
        let other = draw(&pool, 3, &mut Rng::new(43));
        assert_ne!(first, other, "不同种子结果应不同");
    }

    #[test]
    fn scroll_names_allow_repeats() {
        let students = sample();
        let pool: Vec<&Student> = students.iter().take(1).collect();
        let names = scroll_names(&pool, 6, &mut Rng::new(1));
        assert_eq!(names.len(), 6);
        assert!(names.iter().all(|name| name == "张三"));
        assert!(scroll_names(&[], 3, &mut Rng::new(1)).is_empty());
    }

    #[test]
    fn rng_below_stays_in_range() {
        let mut rng = Rng::new(0);
        assert_eq!(rng.below(1), 0);
        for _ in 0..128 {
            assert!(rng.below(7) < 7);
        }
    }
}
