//! 倒计时时间计算（纯函数，便于单元测试）。
//!
//! 行为对齐旧版实现：
//! - 目标时间计算：目标未到或循环关闭时使用原目标，
//!   已过则按循环单位顺延到未来；年/月按真实日历推进（闰年、月末自动处理），
//!   日/时/分/秒直接跳到未来一次，不补跑错过的周期。
//! - 剩余时间格式化：三种显示格式与“已结束”、起始日加一天。

use chrono::{
    DateTime, Days, Duration, Local, LocalResult, Months, NaiveDate, NaiveDateTime, TimeZone,
};

/// 默认目标时间（与配置默认值一致）。
pub const DEFAULT_TARGET: &str = "2000-06-07 00:00:00";

/// 目标时间文本格式。
pub const TARGET_FORMAT: &str = "%Y-%m-%d %H:%M:%S";

/// 过期显示文本。
pub const ENDED_TEXT: &str = "已结束";

/// 循环顺延的最大推进次数（防御极端目标时间造成长时间循环）。
const MAX_CYCLE_STEPS: usize = 2400;

/// 每天的秒数（起始日与天数换算使用）。
const SECONDS_PER_DAY: i64 = 86_400;

/// 解析目标时间 `YYYY-MM-DD HH:MM:SS`，失败返回 `None`。
pub fn parse_target(text: &str) -> Option<NaiveDateTime> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    NaiveDateTime::parse_from_str(text, TARGET_FORMAT).ok()
}

/// 默认目标时间（配置无法解析时的兜底）。
pub fn default_target() -> NaiveDateTime {
    parse_target(DEFAULT_TARGET).unwrap_or_else(|| {
        NaiveDate::from_ymd_opt(2000, 6, 7)
            .and_then(|date| date.and_hms_opt(0, 0, 0))
            .expect("默认目标时间为合法日期")
    })
}

/// 本地时间转换：夏令时重叠取较早时刻，不存在的时刻按 UTC 解释兜底。
fn localize(naive: NaiveDateTime) -> DateTime<Local> {
    match Local.from_local_datetime(&naive) {
        LocalResult::Single(time) => time,
        LocalResult::Ambiguous(earliest, _) => earliest,
        LocalResult::None => DateTime::<Local>::from(naive.and_utc()),
    }
}

/// 生效目标时间：按循环单位把已过去的目标顺延到未来。
///
/// - `cycle = none` 或目标在未来：原样返回；
/// - `year` / `month`：按真实日历逐月（逐年）推进，遇到月末自动按 chrono 规则收敛
///   （例如 1 月 31 日加一个月得到 2 月末），闰年 2 月 29 日在平年收敛为 2 月 28 日；
/// - `day`：按真实日历跳天；
/// - `hour` / `minute` / `second`：按步长直接跳到未来，睡眠或卡顿错过的周期不补跑；
/// - 推进次数超过上限或日期越界时回退原目标，保证函数始终返回确定结果。
pub fn effective_target(
    target: NaiveDateTime,
    cycle: &str,
    now: DateTime<Local>,
) -> DateTime<Local> {
    let target = localize(target);
    if cycle == "none" || target > now {
        return target;
    }

    match cycle {
        "second" | "minute" | "hour" => {
            let step = match cycle {
                "second" => 1,
                "minute" => 60,
                _ => 3_600,
            };
            let diff = (now - target).num_seconds().max(0);
            let times = diff / step + 1;
            let next = target + Duration::seconds(times.saturating_mul(step));
            if next > now {
                next
            } else {
                now + Duration::seconds(step)
            }
        }
        "day" => {
            let diff = (now - target).num_seconds().max(0);
            let days = (diff / SECONDS_PER_DAY + 1).clamp(1, 100_000) as u64;
            let mut next = target.checked_add_days(Days::new(days)).unwrap_or(target);
            // 极端情况下（跨夏令时）再补一天，避免仍落在过去
            let mut guard = 0;
            while next <= now && guard < 4 {
                match next.checked_add_days(Days::new(1)) {
                    Some(value) => next = value,
                    None => break,
                }
                guard += 1;
            }
            if next > now { next } else { target }
        }
        "month" | "year" => {
            let step = if cycle == "year" { 12 } else { 1 };
            let mut current = target;
            for _ in 0..MAX_CYCLE_STEPS {
                let next = match current.checked_add_months(Months::new(step)) {
                    Some(value) => value,
                    None => return target,
                };
                current = next;
                if current > now {
                    return current;
                }
            }
            target
        }
        _ => target,
    }
}

/// 剩余秒数（目标减当前，可为负）。
pub fn remaining_seconds(target: DateTime<Local>, now: DateTime<Local>) -> i64 {
    (target - now).num_seconds()
}

/// 按显示格式输出剩余时间。
///
/// - `hms`：总小时（可超过 24）:分:秒；
/// - `full`：N年M月D日 H时M分S秒，按真实日历从当前日期逐月拆分；
/// - `days`：N天 HH:MM:SS；
/// - 剩余时间小于等于 0 时显示“已结束”；
/// - `include_start_day` 为真时统一加 1 天（已结束不追加）。
pub fn format_remaining(
    remaining: i64,
    format: &str,
    include_start_day: bool,
    now: DateTime<Local>,
) -> String {
    if remaining <= 0 {
        return ENDED_TEXT.to_string();
    }
    let remaining = if include_start_day {
        remaining + SECONDS_PER_DAY
    } else {
        remaining
    };

    let days = remaining / SECONDS_PER_DAY;
    let total_hours = remaining / 3_600;
    let hours_of_day = total_hours % 24;
    let minutes = (remaining / 60) % 60;
    let seconds = remaining % 60;

    match format {
        "days" => format!("{days}天 {hours_of_day:02}:{minutes:02}:{seconds:02}"),
        "full" => format_full(remaining, now),
        _ => format!("{total_hours}:{minutes:02}:{seconds:02}"),
    }
}

/// 完整格式：按真实日历把剩余天数拆成“年 / 月 / 日”，时分秒始终显示。
fn format_full(remaining: i64, now: DateTime<Local>) -> String {
    let mut days_left = remaining / SECONDS_PER_DAY;
    let hour = (remaining / 3_600) % 24;
    let minute = (remaining / 60) % 60;
    let second = remaining % 60;

    let mut cursor = now.date_naive();
    let mut months_total: i64 = 0;
    for _ in 0..MAX_CYCLE_STEPS {
        let Some(next) = cursor.checked_add_months(Months::new(1)) else {
            break;
        };
        let month_days = (next - cursor).num_days();
        if days_left < month_days {
            break;
        }
        days_left -= month_days;
        months_total += 1;
        cursor = next;
    }

    let years = months_total / 12;
    let months = months_total % 12;
    let mut text = String::new();
    if years > 0 {
        text.push_str(&format!("{years}年"));
    }
    if months > 0 {
        text.push_str(&format!("{months}月"));
    }
    if days_left > 0 {
        text.push_str(&format!("{days_left}日"));
    }
    text.push_str(&format!("{hour:02}时{minute:02}分{second:02}秒"));
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Datelike;

    /// 构造本地时间，便于测试。
    fn local(
        year: i32,
        month: u32,
        day: u32,
        hour: u32,
        minute: u32,
        second: u32,
    ) -> DateTime<Local> {
        localize(
            NaiveDate::from_ymd_opt(year, month, day)
                .and_then(|date| date.and_hms_opt(hour, minute, second))
                .expect("合法日期"),
        )
    }

    fn naive(
        year: i32,
        month: u32,
        day: u32,
        hour: u32,
        minute: u32,
        second: u32,
    ) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(year, month, day)
            .and_then(|date| date.and_hms_opt(hour, minute, second))
            .expect("合法日期")
    }

    fn expect(text: &str) -> NaiveDateTime {
        parse_target(text).expect("解析目标时间")
    }

    #[test]
    fn parse_target_accepts_standard_text() {
        assert_eq!(
            parse_target("2027-06-07 09:00:00"),
            Some(naive(2027, 6, 7, 9, 0, 0))
        );
        assert_eq!(
            parse_target("  2027-06-07 09:00:00 "),
            Some(naive(2027, 6, 7, 9, 0, 0))
        );
        assert_eq!(parse_target(""), None);
        assert_eq!(parse_target("2027-06-07"), None);
        assert_eq!(parse_target("2027-13-07 09:00:00"), None);
        assert_eq!(parse_target("2027-02-30 09:00:00"), None);
        assert_eq!(parse_target("2027-06-07 09:00:00 额外"), None);
        assert_eq!(parse_target(DEFAULT_TARGET), Some(default_target()));
    }

    #[test]
    fn cycle_none_and_future_keep_target() {
        let now = local(2026, 12, 20, 8, 0, 0);
        let future = expect("2027-06-07 09:00:00");
        assert_eq!(effective_target(future, "none", now), localize(future));
        assert_eq!(effective_target(future, "year", now), localize(future));

        let past = expect("2020-01-01 00:00:00");
        assert_eq!(effective_target(past, "none", now), localize(past));
    }

    #[test]
    fn cycle_year_advances_to_next_anniversary() {
        let now = local(2026, 12, 20, 8, 0, 0);
        let target = expect("2020-03-01 00:00:00");
        assert_eq!(
            effective_target(target, "year", now),
            local(2027, 3, 1, 0, 0, 0)
        );
    }

    #[test]
    fn cycle_year_handles_leap_day() {
        let now = local(2025, 1, 1, 0, 0, 0);
        let target = expect("2024-02-29 06:30:00");
        // 平年没有 2 月 29 日：按 chrono 规则收敛到 2 月 28 日
        assert_eq!(
            effective_target(target, "year", now),
            local(2025, 2, 28, 6, 30, 0)
        );
    }

    #[test]
    fn cycle_month_clamps_month_end() {
        let target = expect("2024-01-31 12:00:00");
        // 1/31 已过：加一个月得到 2 月末（2/29，闰年），仍在未来
        assert_eq!(
            effective_target(target, "month", local(2024, 2, 15, 0, 0, 0)),
            local(2024, 2, 29, 12, 0, 0)
        );
        // 继续顺延：2/29 加一个月为 3/29
        assert_eq!(
            effective_target(target, "month", local(2024, 3, 1, 0, 0, 0)),
            local(2024, 3, 29, 12, 0, 0)
        );
        // 平年 1/31 加一个月为 2/28
        assert_eq!(
            effective_target(
                expect("2025-01-31 00:00:00"),
                "month",
                local(2025, 2, 1, 0, 0, 0)
            ),
            local(2025, 2, 28, 0, 0, 0)
        );
    }

    #[test]
    fn cycle_day_uses_real_calendar() {
        let target = expect("2024-02-28 10:00:00");
        assert_eq!(
            effective_target(target, "day", local(2024, 2, 28, 11, 0, 0)),
            local(2024, 2, 29, 10, 0, 0)
        );
        // 跨年
        assert_eq!(
            effective_target(target, "day", local(2024, 12, 31, 23, 0, 0)),
            local(2025, 1, 1, 10, 0, 0)
        );
    }

    #[test]
    fn cycle_short_units_skip_missed_periods() {
        let target = expect("2024-01-01 00:00:30");
        let now = local(2024, 1, 1, 0, 5, 10);
        // 相差 280 秒：跳到下一个整秒周期，不补跑错过的 280 次
        assert_eq!(
            effective_target(target, "second", now),
            local(2024, 1, 1, 0, 5, 11)
        );

        let target = expect("2024-01-01 00:00:00");
        let now = local(2024, 1, 1, 3, 20, 0);
        assert_eq!(
            effective_target(target, "minute", now),
            local(2024, 1, 1, 3, 21, 0)
        );
        assert_eq!(
            effective_target(target, "hour", now),
            local(2024, 1, 1, 4, 0, 0)
        );
    }

    #[test]
    fn cycle_short_units_recover_from_long_sleep() {
        // 休眠 10 天后仍应顺延到未来，而不是补跑每一秒
        let target = expect("2024-01-01 00:00:00");
        let now = local(2024, 1, 11, 0, 0, 0);
        let next = effective_target(target, "second", now);
        assert!(next > now);
        assert_eq!((next - now).num_seconds(), 1);
    }

    #[test]
    fn remaining_seconds_is_signed() {
        let now = local(2026, 12, 20, 8, 0, 0);
        let target = localize(expect("2026-12-20 08:01:00"));
        assert_eq!(remaining_seconds(target, now), 60);
        assert_eq!(
            remaining_seconds(localize(expect("2026-12-20 07:59:00")), now),
            -60
        );
    }

    #[test]
    fn format_hms_shows_total_hours() {
        let now = local(2026, 12, 20, 0, 0, 0);
        assert_eq!(format_remaining(3_661, "hms", false, now), "1:01:01");
        assert_eq!(format_remaining(90_061, "hms", false, now), "25:01:01");
        assert_eq!(format_remaining(1, "hms", false, now), "0:00:01");
    }

    #[test]
    fn format_days_and_start_day() {
        let now = local(2026, 12, 20, 0, 0, 0);
        assert_eq!(
            format_remaining(2 * 86_400 + 3_661, "days", false, now),
            "2天 01:01:01"
        );
        // 起始日：额外加一天
        assert_eq!(
            format_remaining(2 * 86_400 + 3_661, "days", true, now),
            "3天 01:01:01"
        );
        assert_eq!(format_remaining(3_661, "hms", true, now), "25:01:01");
    }

    #[test]
    fn format_full_uses_real_calendar() {
        // 1 月 31 日起算，剩余 29 天正好跨到 2 月末：显示“1月”
        let now = local(2024, 1, 31, 12, 0, 0);
        let remaining = 29 * 86_400 + 2 * 3_600 + 5;
        assert_eq!(
            format_remaining(remaining, "full", false, now),
            "1月02时00分05秒"
        );

        // 跨年：2024-11-30 起算 31 天 → 1 个月（11/30→12/30）+ 1 天
        let now = local(2024, 11, 30, 0, 0, 0);
        assert_eq!(
            format_remaining(31 * 86_400, "full", false, now),
            "1月1日00时00分00秒"
        );

        // 超过一年：15 个月零 3 小时
        let now = local(2024, 1, 1, 0, 0, 0);
        let mut days = 0;
        let mut cursor = now.date_naive();
        for _ in 0..15 {
            let next = cursor.checked_add_months(Months::new(1)).expect("加月");
            days += (next - cursor).num_days();
            cursor = next;
        }
        let remaining = days * 86_400 + 3 * 3_600;
        assert_eq!(
            format_remaining(remaining, "full", false, now),
            "1年3月03时00分00秒"
        );
    }

    #[test]
    fn format_full_omits_zero_parts() {
        let now = local(2024, 6, 1, 0, 0, 0);
        assert_eq!(format_remaining(59, "full", false, now), "00时00分59秒");
        assert_eq!(format_remaining(3_600, "full", false, now), "01时00分00秒");
        assert_eq!(
            format_remaining(2 * 86_400, "full", false, now),
            "2日00时00分00秒"
        );
    }

    #[test]
    fn expired_shows_ended_text() {
        let now = local(2026, 12, 20, 0, 0, 0);
        for format in ["hms", "full", "days"] {
            assert_eq!(format_remaining(0, format, false, now), ENDED_TEXT);
            assert_eq!(format_remaining(-10, format, true, now), ENDED_TEXT);
        }
    }

    #[test]
    fn extreme_target_is_bounded() {
        // 目标在千年前，逐年推进只做有限次循环并仍返回未来时间
        let now = local(2026, 12, 20, 0, 0, 0);
        let target = expect("1000-01-01 00:00:00");
        let next = effective_target(target, "year", now);
        assert!(next > now, "应顺延到未来：{next:?}");
        assert!(next.year() >= 2027);

        // 目标在千年后但已过不了（未来）：原样返回
        let future = expect("9999-12-31 00:00:00");
        assert_eq!(effective_target(future, "year", now), localize(future));
    }
}
