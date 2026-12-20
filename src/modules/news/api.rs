//! 60s API 客户端：响应解析、原文链接校验与后台请求（含一次重试）。
//!
//! - 接口：`https://60s.viki.moe/v2/60s`，返回 `{ code, message, data }`；
//! - 指定日期：`https://60s.viki.moe/v2/60s?date=YYYY-MM-DD`（近一年内有效，
//!   更早的日期接口会回退到当天，因此随机回顾只在过去 365 天内取日期）；
//! - 单次请求超时 10 秒，失败自动重试一次，含重试的总耗时不超过 20 秒；
//! - 请求由模块放到后台线程执行，本模块只提供阻塞式 [`fetch`] / [`fetch_date`]；
//! - 日志只记录失败原因与条目数，不输出完整响应体；
//! - `link` 字段可能缺失或异常，展示前必须经 [`openable_link`] 校验。

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::core::http::{HttpClient, MAX_BODY_BYTES};

/// 新闻接口地址。
pub const ENDPOINT: &str = "https://60s.viki.moe/v2/60s";
/// 单次请求超时。
const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(10);
/// 含重试在内的总耗时上限。
const TOTAL_BUDGET: Duration = Duration::from_secs(20);
/// 允许的最大尝试次数（首次 + 重试一次）。
const MAX_ATTEMPTS: usize = 2;
/// 原文链接允许的最大长度。
const MAX_LINK_LEN: usize = 2048;

/// 接口 `data` 字段。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NewsData {
    /// 日期（`YYYY-MM-DD`）。
    pub date: String,
    /// 新闻条目。
    pub news: Vec<String>,
    /// 每日提示。
    pub tip: String,
    /// 星期（如“星期日”）。
    pub day_of_week: String,
    /// 农历日期。
    pub lunar_date: String,
    /// 原文链接（可能不可用或含异常内容，使用前需校验）。
    pub link: String,
    /// 接口数据更新时间。
    pub api_updated: String,
}

/// 接口外层响应。
#[derive(Debug, Deserialize)]
struct ApiResponse {
    #[serde(default)]
    code: i64,
    #[serde(default)]
    message: String,
    #[serde(default)]
    data: Option<NewsData>,
}

/// 解析接口响应文本。
///
/// `code != 200`、缺少 `data` 或新闻条目为空都视为失败，
/// 错误信息为可直接展示的中文。
pub fn parse_response(text: &str) -> Result<NewsData, String> {
    let response: ApiResponse =
        serde_json::from_str(text).map_err(|err| format!("解析新闻数据失败：{err}"))?;

    if response.code != 200 {
        let message: String = response.message.trim().chars().take(120).collect();
        let message = if message.is_empty() {
            "接口未说明原因".to_string()
        } else {
            message
        };
        return Err(format!("接口返回错误（code {}）：{message}", response.code));
    }

    let Some(mut data) = response.data else {
        return Err("接口未返回新闻数据".to_string());
    };

    data.date = data.date.trim().to_string();
    data.tip = data.tip.trim().to_string();
    data.day_of_week = data.day_of_week.trim().to_string();
    data.lunar_date = data.lunar_date.trim().to_string();
    data.link = data.link.trim().to_string();
    data.api_updated = data.api_updated.trim().to_string();
    data.news = data
        .news
        .iter()
        .map(|item| item.trim().to_string())
        .filter(|item| !item.is_empty())
        .collect();
    if data.news.is_empty() {
        return Err("接口未返回新闻内容".to_string());
    }
    Ok(data)
}

/// 校验原文链接：仅接受带主机名的 `http` / `https` 地址。
///
/// 返回去掉首尾空白后的链接；含空白、控制字符或协议不是 http(s) 时返回 `None`。
pub fn openable_link(link: &str) -> Option<&str> {
    let url = link.trim();
    if url.is_empty() || url.len() > MAX_LINK_LEN {
        return None;
    }
    if url.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
        return None;
    }
    let rest = strip_scheme(url)?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    (host.contains('.') && host.len() >= 3).then_some(url)
}

/// 去掉 `http://` 或 `https://` 前缀（大小写不敏感）。
fn strip_scheme(url: &str) -> Option<&str> {
    ["https://", "http://"].iter().find_map(|scheme| {
        let head = url.get(..scheme.len())?;
        head.eq_ignore_ascii_case(scheme)
            .then(|| &url[scheme.len()..])
    })
}

/// 请求并解析新闻；失败自动重试一次。
///
/// 第一参数为模块持有的网络客户端（含统一 UA 与连接超时），
/// 单次请求在这里再收紧到 10 秒。
pub fn fetch(http: &HttpClient, url: &str) -> Result<NewsData, String> {
    let deadline = Instant::now() + TOTAL_BUDGET;
    let mut last_error = String::new();

    for attempt in 1..=MAX_ATTEMPTS {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        if remaining.is_zero() {
            break;
        }
        let timeout = remaining.min(ATTEMPT_TIMEOUT);
        match request_once(http, url, timeout).and_then(|text| parse_response(&text)) {
            Ok(data) => return Ok(data),
            Err(err) => {
                log::warn!("获取网络小新闻失败（第 {attempt} 次）：{err}");
                last_error = err;
            }
        }
    }

    if last_error.is_empty() {
        last_error = "请求超时，未能在限定时间内完成".to_string();
    }
    Err(last_error)
}

/// 请求指定日期（`YYYY-MM-DD`）的新闻；失败自动重试一次。
pub fn fetch_date(http: &HttpClient, date: &str) -> Result<NewsData, String> {
    fetch(http, &dated_endpoint(date))
}

/// 指定日期的接口地址。
pub fn dated_endpoint(date: &str) -> String {
    format!("{ENDPOINT}?date={date}")
}

/// 单次请求：带独立超时地读取响应文本。
fn request_once(http: &HttpClient, url: &str, timeout: Duration) -> Result<String, String> {
    let request = http
        .agent()
        .get(url)
        .config()
        .timeout_global(Some(timeout))
        .build();
    let mut response = request.call().map_err(|err| describe_error(&err))?;
    response
        .body_mut()
        .with_config()
        .limit(MAX_BODY_BYTES)
        .read_to_string()
        .map_err(|err| format!("读取新闻响应失败：{err}"))
}

/// 网络错误 → 可读中文。
fn describe_error(err: &ureq::Error) -> String {
    match err {
        ureq::Error::StatusCode(code) => format!("服务器返回 HTTP {code}"),
        ureq::Error::Timeout(_) | ureq::Error::BodyStalled => {
            "请求超时，请检查网络后重试".to_string()
        }
        ureq::Error::HostNotFound => "无法解析服务器地址，请检查网络".to_string(),
        ureq::Error::ConnectionFailed => "无法连接服务器，请检查网络".to_string(),
        other => format!("网络请求失败：{other}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 接口真实结构的最小样例（仅用于解析测试，不访问网络）。
    const SAMPLE: &str = r#"{
      "code": 200,
      "message": "success",
      "data": {
        "date": "2026-12-20",
        "news": ["  第一条新闻  ", "", "第二条新闻"],
        "cover": "https://example.com/cover.png",
        "tip": " 今天也要加油 ",
        "image": "https://example.com/image.png",
        "link": "https://example.com/news",
        "created": "2026-12-20T08:00:00+08:00",
        "day_of_week": "星期日",
        "lunar_date": "丙午年十一月十二",
        "api_updated": "2026-12-20T08:00:05+08:00"
      }
    }"#;

    #[test]
    fn dated_endpoint_appends_date_query() {
        assert_eq!(
            dated_endpoint("2026-01-02"),
            "https://60s.viki.moe/v2/60s?date=2026-01-02"
        );
        assert!(dated_endpoint("2026-01-02").starts_with(ENDPOINT));
    }

    #[test]
    fn parses_sample_response() {
        let data = parse_response(SAMPLE).expect("解析样例");
        assert_eq!(data.date, "2026-12-20");
        assert_eq!(data.day_of_week, "星期日");
        assert_eq!(data.lunar_date, "丙午年十一月十二");
        assert_eq!(data.tip, "今天也要加油");
        assert_eq!(data.link, "https://example.com/news");
        assert_eq!(data.api_updated, "2026-12-20T08:00:05+08:00");
        assert_eq!(
            data.news,
            vec!["第一条新闻", "第二条新闻"],
            "空白条目被丢弃"
        );
    }

    #[test]
    fn rejects_error_code() {
        let err = parse_response(r#"{ "code": 500, "message": "服务异常" }"#).unwrap_err();
        assert!(err.contains("500"), "{err}");
        assert!(err.contains("服务异常"), "{err}");

        // 缺少 message 时给出兜底说明
        let err = parse_response(r#"{ "code": 403 }"#).unwrap_err();
        assert!(err.contains("接口未说明原因"), "{err}");
    }

    #[test]
    fn rejects_missing_or_empty_news() {
        let err = parse_response(r#"{ "code": 200, "message": "ok" }"#).unwrap_err();
        assert!(err.contains("未返回新闻数据"), "{err}");

        let err =
            parse_response(r#"{ "code": 200, "data": { "date": "2026-12-20", "news": ["  "] } }"#)
                .unwrap_err();
        assert!(err.contains("未返回新闻内容"), "{err}");
    }

    #[test]
    fn rejects_invalid_json() {
        let err = parse_response("<html>502 Bad Gateway</html>").unwrap_err();
        assert!(err.contains("解析新闻数据失败"), "{err}");
    }

    #[test]
    fn openable_link_accepts_http_and_https() {
        assert_eq!(
            openable_link(" https://example.com/a?b=1&c=2 "),
            Some("https://example.com/a?b=1&c=2")
        );
        assert_eq!(
            openable_link("HTTP://news.example.com"),
            Some("HTTP://news.example.com"),
            "协议大小写不敏感"
        );
    }

    #[test]
    fn openable_link_rejects_abnormal_text() {
        for text in [
            "",
            "   ",
            "example.com",
            "ftp://example.com",
            "javascript:alert(1)",
            "https://",
            "https://example.com/a b",
            "https://exa\tmple.com",
            "https:///path",
            "不是链接",
        ] {
            assert_eq!(openable_link(text), None, "应拒绝：{text:?}");
        }
        // 超长链接同样拒绝
        let long = format!("https://example.com/{}", "a".repeat(MAX_LINK_LEN));
        assert_eq!(openable_link(&long), None);
    }
}
