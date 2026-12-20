//! 一言：本地语句、网络获取、已看去重与渐隐渐显切换。
//!
//! - 本地：`data\hitokoto\*.txt`（UTF-8，每行一句），目录为空时生成 `default.txt`；
//!   每次刷新重新扫描目录，允许用户随时新增文件；
//! - 网络：`v1.hitokoto.cn`，后台线程请求后经通道回传，失败保留当前句子；
//! - 来源：仅本地 / 仅网络 / 本地和网络（旧版行为：随机二选一，网络失败兜底本地）；
//! - 去重：已看记录使用 `core::History`，一轮看完全部清空重新开始。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::core::history::{History, HistoryKind};
use crate::core::module::ModuleCtx;
use crate::core::paths::Paths;

use super::config::CountdownConfig;

/// 网络一言接口（`c` 参数为空表示全部类型）。
const NETWORK_ENDPOINT: &str = "https://v1.hitokoto.cn/?charset=utf-8&encode=json";

/// 网络返回已看句子时最多连续请求的次数。
const MAX_NETWORK_RETRIES: usize = 6;

/// 单个本地文件读取上限（512KB，防御异常超大文件）。
const MAX_LOCAL_FILE_BYTES: u64 = 512 * 1024;

/// 刷新间隔兜底值（秒）。
const DEFAULT_REFRESH_SEC: i64 = 60;

/// 渐隐时长。
const FADE_OUT: Duration = Duration::from_millis(220);
/// 渐显时长。
const FADE_IN: Duration = Duration::from_millis(260);

/// 网络一言类型（`c` 参数），与旧版 `hitokoto_category.h` 一致。
pub const CATEGORIES: [(&str, &str); 13] = [
    ("", "全部"),
    ("a", "动画"),
    ("b", "漫画"),
    ("c", "游戏"),
    ("d", "文学"),
    ("e", "原创"),
    ("f", "来自网络"),
    ("g", "其他"),
    ("h", "影视"),
    ("i", "诗词"),
    ("j", "网易云"),
    ("k", "哲学"),
    ("l", "抖机灵"),
];

/// 默认本地一言（首次运行生成 `default.txt`）。
const DEFAULT_LINES: [&str; 12] = [
    "纵有疾风起，人生不言弃。",
    "保持热爱，奔赴山海。",
    "星光不问赶路人，时光不负有心人。",
    "路虽远，行则将至；事虽难，做则必成。",
    "长风破浪会有时，直挂云帆济沧海。",
    "山有木兮木有枝，心悦君兮君不知。",
    "生活不是等待风暴过去，而是学会在雨中起舞。",
    "既然选择了远方，便只顾风雨兼程。",
    "不驰于空想，不骛于虚声。",
    "心有热爱，眼有光芒，脚下有力量。",
    "所有的努力都不会被辜负，只是需要一点时间。",
    "愿你以渺小启程，以伟大结束。",
];

/// 拼接网络一言请求地址。
pub fn network_url(category: &str) -> String {
    let category = category.trim();
    if category.is_empty() {
        NETWORK_ENDPOINT.to_string()
    } else {
        format!("{NETWORK_ENDPOINT}&c={category}")
    }
}

/// 刷新间隔（秒）：配置小于等于 0 时按 60 秒处理。
pub fn refresh_seconds(cfg: &CountdownConfig) -> u64 {
    let seconds = cfg.hitokoto.refresh_sec;
    if seconds <= 0 {
        DEFAULT_REFRESH_SEC as u64
    } else {
        seconds.min(86_400) as u64
    }
}

/// 读取本地一言：扫描 `data\hitokoto\*.txt`，为空时生成 `default.txt`。
///
/// 每次调用都重新扫描目录，因此运行期新增/修改文件会在下一次刷新时生效。
pub fn load_local_texts(paths: &Paths) -> Vec<String> {
    let dir = paths.data_sub("hitokoto");
    if let Err(err) = fs::create_dir_all(&dir) {
        log::warn!("创建本地一言目录 {} 失败：{err}", dir.display());
        return Vec::new();
    }

    let mut files = txt_files(&dir);
    if files.is_empty() {
        write_default_file(&dir);
        files = txt_files(&dir);
    }

    let mut texts = Vec::new();
    for file in files {
        let size = fs::metadata(&file).map(|meta| meta.len()).unwrap_or(0);
        if size > MAX_LOCAL_FILE_BYTES {
            log::warn!("本地一言文件 {} 超过 512KB，已跳过", file.display());
            continue;
        }
        let bytes = match fs::read(&file) {
            Ok(bytes) => bytes,
            Err(err) => {
                log::warn!("读取本地一言 {} 失败：{err}", file.display());
                continue;
            }
        };
        let content = String::from_utf8_lossy(&bytes);
        let content = content.strip_prefix('\u{feff}').unwrap_or(&content);
        for line in content.lines() {
            let line = line.trim();
            if !line.is_empty() {
                texts.push(line.to_string());
            }
        }
    }
    texts
}

/// 目录下全部 `.txt`（按文件名排序）。
fn txt_files(dir: &Path) -> Vec<PathBuf> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) => {
            log::warn!("读取目录 {} 失败：{err}", dir.display());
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

/// 写入默认文件 `default.txt`。
fn write_default_file(dir: &Path) {
    let path = dir.join("default.txt");
    let mut text = String::new();
    for line in DEFAULT_LINES {
        text.push_str(line);
        text.push('\n');
    }
    if let Err(err) = fs::write(&path, text.as_bytes()) {
        log::warn!("写入默认一言文件 {} 失败：{err}", path.display());
    }
}

/// 渐隐渐显阶段。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// 稳定显示。
    Steady,
    /// 渐隐中。
    Out,
    /// 渐显中。
    In,
}

/// 动画推进结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FadeStep {
    /// 没有动画。
    Idle,
    /// 动画进行中。
    Animating,
    /// 已完全渐隐，应换句。
    Swap,
}

/// 渐隐渐显状态机（与来源无关，便于单元测试）。
#[derive(Debug)]
struct Fade {
    phase: Phase,
    alpha: f32,
}

impl Default for Fade {
    fn default() -> Self {
        Self {
            phase: Phase::Steady,
            alpha: 1.0,
        }
    }
}

impl Fade {
    /// 开始一次切换：先渐隐，换句后再渐显。
    fn begin(&mut self) {
        self.phase = Phase::Out;
    }

    /// 当前透明度（0~1）。
    fn alpha(&self) -> f32 {
        self.alpha
    }

    /// 是否正在动画。
    fn is_animating(&self) -> bool {
        self.phase != Phase::Steady
    }

    /// 推进动画，返回本步应执行的动作。
    fn advance(&mut self, delta: Duration) -> FadeStep {
        match self.phase {
            Phase::Steady => FadeStep::Idle,
            Phase::Out => {
                self.alpha -= delta.as_secs_f32() / FADE_OUT.as_secs_f32();
                if self.alpha <= 0.0 {
                    self.alpha = 0.0;
                    self.phase = Phase::In;
                    FadeStep::Swap
                } else {
                    FadeStep::Animating
                }
            }
            Phase::In => {
                self.alpha += delta.as_secs_f32() / FADE_IN.as_secs_f32();
                if self.alpha >= 1.0 {
                    self.alpha = 1.0;
                    self.phase = Phase::Steady;
                }
                FadeStep::Animating
            }
        }
    }
}

/// 一言管理器。
#[derive(Default)]
pub struct HitokotoManager {
    /// 本地语句缓存（每次刷新重新扫描）。
    texts: Vec<String>,
    /// 当前显示的句子。
    current: String,
    /// 待切换句子。
    pending: Option<String>,
    /// 渐隐渐显状态。
    fade: Fade,
    /// 在途网络请求的接收端；`None` 表示没有请求在途。
    request: Option<Receiver<Result<String, String>>>,
    /// 下次刷新时刻。
    next_fetch: Option<Instant>,
    /// 上次推进动画的时刻。
    last_tick: Option<Instant>,
}

impl HitokotoManager {
    /// 启动：加载本地语句并立即取一句。
    pub fn start(&mut self, ctx: &ModuleCtx, cfg: &CountdownConfig) {
        self.texts = load_local_texts(ctx.paths());
        log::info!("已加载 {} 句本地一言", self.texts.len());
        self.last_tick = Some(Instant::now());
        self.fetch_next(ctx, cfg);
        self.next_fetch = Some(Instant::now() + Duration::from_secs(refresh_seconds(cfg)));
    }

    /// 停止：丢弃接收端，后台线程在发送时自然退出。
    pub fn stop(&mut self) {
        self.request = None;
        self.pending = None;
    }

    /// 当前句子。
    pub fn current(&self) -> &str {
        &self.current
    }

    /// 当前透明度（0~1）。
    pub fn alpha(&self) -> f32 {
        self.fade.alpha()
    }

    /// 是否正在切换动画。
    pub fn is_animating(&self) -> bool {
        self.fade.is_animating()
    }

    /// 每帧推进：轮询网络结果、推进动画、到期刷新。
    pub fn tick(&mut self, ctx: &ModuleCtx, cfg: &CountdownConfig) {
        let now = Instant::now();
        let delta = self
            .last_tick
            .map(|last| now.saturating_duration_since(last))
            .unwrap_or_default();
        self.last_tick = Some(now);

        self.poll_network(ctx, cfg);

        if self.fade.advance(delta) == FadeStep::Swap {
            if let Some(next) = self.pending.take() {
                self.current = next;
            }
        }

        let due = self.next_fetch.is_none_or(|due| now >= due);
        if due && self.request.is_none() {
            self.fetch_next(ctx, cfg);
            self.next_fetch = Some(now + Duration::from_secs(refresh_seconds(cfg)));
        }
    }

    /// 按配置来源取下一句。
    fn fetch_next(&mut self, ctx: &ModuleCtx, cfg: &CountdownConfig) {
        match cfg.hitokoto.source.as_str() {
            "local" => {
                self.take_local(ctx);
            }
            "network" => {
                self.start_network(ctx, cfg);
            }
            _ => {
                // 本地和网络：随机二选一，网络失败时兜底本地
                if random_below(2) == 0 {
                    self.take_local(ctx);
                } else {
                    self.start_network(ctx, cfg);
                }
            }
        }
    }

    /// 取一句本地语句。
    fn take_local(&mut self, ctx: &ModuleCtx) {
        if self.pick_local(ctx.paths(), ctx.history()) {
            self.fade.begin();
        }
    }

    /// 从本地语句中挑选一句：优先未看过且不与当前重复，全部看过则清空记录重来。
    fn pick_local(&mut self, paths: &Paths, history: &History) -> bool {
        self.texts = load_local_texts(paths);
        if self.texts.is_empty() {
            log::warn!("本地一言为空且无法生成默认文件，保留当前句子");
            return false;
        }

        let mut candidates = history.collect_unseen(HistoryKind::LocalHitokoto, &self.texts);
        candidates.retain(|text| self.texts.len() < 2 || *text != self.current);
        if candidates.is_empty() {
            if let Err(err) = history.clear(HistoryKind::LocalHitokoto) {
                log::warn!("清空本地一言已看记录失败：{err}");
            }
            candidates = self.texts.clone();
            candidates.retain(|text| self.texts.len() < 2 || *text != self.current);
            if candidates.is_empty() {
                candidates.push(self.texts[0].clone());
            }
        }

        let picked = candidates[random_below(candidates.len())].clone();
        if let Err(err) = history.mark_seen(HistoryKind::LocalHitokoto, &picked) {
            log::warn!("记录本地一言已看失败：{err}");
        }
        self.pending = Some(picked);
        true
    }

    /// 启动后台线程请求网络一言（已有请求在途时忽略）。
    fn start_network(&mut self, ctx: &ModuleCtx, cfg: &CountdownConfig) {
        if self.request.is_some() {
            return;
        }
        let url = network_url(&cfg.hitokoto.category);
        let http = ctx.http().clone();
        let history = ctx.history().clone();
        let (tx, rx) = mpsc::channel();

        let spawned = std::thread::Builder::new()
            .name("countdown-hitokoto".to_string())
            .spawn(move || {
                let _ = tx.send(fetch_network(&http, &history, &url));
            });
        match spawned {
            Ok(_) => self.request = Some(rx),
            Err(err) => log::warn!("创建一言网络线程失败：{err}"),
        }
    }

    /// 轮询网络结果：成功则切换，失败保留当前句子（本地和网络模式兜底本地）。
    fn poll_network(&mut self, ctx: &ModuleCtx, cfg: &CountdownConfig) {
        let Some(receiver) = self.request.take() else {
            return;
        };
        match receiver.try_recv() {
            Ok(Ok(text)) => self.show_text(text),
            Ok(Err(err)) => {
                log::warn!("获取网络一言失败：{err}");
                if cfg.hitokoto.source == "both" {
                    self.take_local(ctx);
                }
            }
            Err(TryRecvError::Empty) => self.request = Some(receiver),
            Err(TryRecvError::Disconnected) => {
                log::warn!("一言网络线程意外结束");
                if cfg.hitokoto.source == "both" {
                    self.take_local(ctx);
                }
            }
        }
    }

    /// 应用新句子：首句直接显示，其余走渐隐渐显。
    fn show_text(&mut self, text: String) {
        if text.is_empty() || text == self.current {
            return;
        }
        if self.current.is_empty() {
            self.current = text;
        } else {
            self.pending = Some(text);
            self.fade.begin();
        }
    }
}

/// 后台线程：请求网络一言，已看过的句子重新请求，连续命中则开启新一轮。
fn fetch_network(
    http: &crate::core::http::HttpClient,
    history: &History,
    url: &str,
) -> Result<String, String> {
    let mut text = String::new();
    let mut seen = false;
    for _ in 0..MAX_NETWORK_RETRIES {
        match http.get_json::<Value>(url) {
            Ok(value) => {
                text = value
                    .get("hitokoto")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                if text.is_empty() {
                    return Err("响应中没有一言内容".to_string());
                }
                seen = history.is_seen(HistoryKind::NetworkHitokoto, &text);
                if !seen {
                    break;
                }
            }
            Err(err) => return Err(err.to_string()),
        }
    }

    if text.is_empty() {
        return Err("网络一言返回空内容".to_string());
    }
    if seen {
        // 连续多次都取到看过的句子：视为该类型已看完一轮，清空后重新开始
        if let Err(err) = history.clear(HistoryKind::NetworkHitokoto) {
            log::warn!("清空网络一言已看记录失败：{err}");
        }
    }
    if let Err(err) = history.mark_seen(HistoryKind::NetworkHitokoto, &text) {
        log::warn!("记录网络一言已看失败：{err}");
    }
    Ok(text)
}

/// 简单随机数（xorshift64*，避免引入额外依赖），返回 `[0, bound)`。
fn random_below(bound: usize) -> usize {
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

    fn temp_paths(name: &str) -> Paths {
        let root =
            std::env::temp_dir().join(format!("classtools-hk-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("创建测试目录");
        let paths = Paths::at(root);
        paths.ensure_all().expect("创建运行目录");
        paths
    }

    #[test]
    fn empty_directory_generates_default_file() {
        let paths = temp_paths("default");
        let texts = load_local_texts(&paths);
        assert!(texts.len() >= 10, "默认文件至少 10 句：{}", texts.len());
        assert!(texts.iter().all(|text| !text.trim().is_empty()));
        assert!(
            paths.data_sub("hitokoto").join("default.txt").is_file(),
            "应生成 default.txt"
        );
    }

    #[test]
    fn local_files_are_parsed_with_bom_and_blank_lines() {
        let paths = temp_paths("parse");
        let dir = paths.data_sub("hitokoto");
        fs::write(dir.join("a.txt"), "\u{feff}第一句\r\n\r\n  第二句  \n").expect("写入");
        fs::write(dir.join("b.txt"), "第三句\n").expect("写入");
        // 非 txt 文件被忽略
        fs::write(dir.join("ignore.md"), "不应出现\n").expect("写入");

        let texts = load_local_texts(&paths);
        assert_eq!(texts, vec!["第一句", "第二句", "第三句"]);
    }

    #[test]
    fn rescan_picks_up_new_files() {
        let paths = temp_paths("rescan");
        let dir = paths.data_sub("hitokoto");
        fs::write(dir.join("a.txt"), "原有句子\n").expect("写入");
        assert_eq!(load_local_texts(&paths), vec!["原有句子"]);

        fs::write(dir.join("c.txt"), "后来新增\n").expect("写入");
        assert_eq!(load_local_texts(&paths), vec!["原有句子", "后来新增"]);
    }

    #[test]
    fn categories_match_legacy_list() {
        assert_eq!(CATEGORIES.len(), 13);
        assert_eq!(CATEGORIES[0], ("", "全部"));
        assert_eq!(CATEGORIES[12], ("l", "抖机灵"));
        let codes: Vec<&str> = CATEGORIES.iter().map(|(code, _)| *code).collect();
        assert_eq!(
            codes,
            vec![
                "", "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l"
            ]
        );
    }

    #[test]
    fn network_url_appends_category_only_when_needed() {
        assert_eq!(network_url(""), NETWORK_ENDPOINT);
        assert_eq!(network_url("  "), NETWORK_ENDPOINT);
        assert_eq!(network_url("k"), format!("{NETWORK_ENDPOINT}&c=k"));
    }

    #[test]
    fn refresh_seconds_falls_back_to_sixty() {
        let mut cfg = CountdownConfig::default();
        assert_eq!(refresh_seconds(&cfg), 60);
        cfg.hitokoto.refresh_sec = 0;
        assert_eq!(refresh_seconds(&cfg), 60);
        cfg.hitokoto.refresh_sec = -10;
        assert_eq!(refresh_seconds(&cfg), 60);
        cfg.hitokoto.refresh_sec = 5;
        assert_eq!(refresh_seconds(&cfg), 5);
        cfg.hitokoto.refresh_sec = 900_000;
        assert_eq!(refresh_seconds(&cfg), 86_400);
    }

    #[test]
    fn fade_swaps_only_after_full_fade_out() {
        let mut fade = Fade::default();
        assert_eq!(fade.alpha(), 1.0);
        assert!(!fade.is_animating());
        assert_eq!(fade.advance(Duration::from_millis(100)), FadeStep::Idle);

        fade.begin();
        assert!(fade.is_animating());
        assert_eq!(
            fade.advance(Duration::from_millis(110)),
            FadeStep::Animating
        );
        assert!(fade.alpha() < 1.0 && fade.alpha() > 0.0);

        // 渐隐结束：返回换句信号
        assert_eq!(fade.advance(Duration::from_millis(110)), FadeStep::Swap);
        assert_eq!(fade.alpha(), 0.0);

        // 渐显
        assert_eq!(
            fade.advance(Duration::from_millis(130)),
            FadeStep::Animating
        );
        assert!(fade.alpha() > 0.0);
        for _ in 0..8 {
            fade.advance(Duration::from_millis(130));
        }
        assert_eq!(fade.alpha(), 1.0);
        assert!(!fade.is_animating());
    }

    #[test]
    fn show_text_skips_empty_and_repeated() {
        let mut manager = HitokotoManager::default();
        manager.show_text(String::new());
        assert!(manager.current().is_empty());
        manager.show_text("第一句".to_string());
        assert_eq!(manager.current(), "第一句");
        assert!(!manager.is_animating());

        manager.show_text("第一句".to_string());
        assert!(!manager.is_animating(), "重复句子不触发动画");

        manager.show_text("第二句".to_string());
        assert!(manager.is_animating());
        assert_eq!(manager.current(), "第一句", "换句在渐隐结束后进行");
    }

    #[test]
    fn local_pick_prefers_unseen_and_resets_when_exhausted() {
        let paths = temp_paths("pick");
        let dir = paths.data_sub("hitokoto");
        fs::write(dir.join("a.txt"), "甲\n乙\n丙\n").expect("写入");
        let history = History::new(paths.clone());
        history
            .mark_seen(HistoryKind::LocalHitokoto, "甲")
            .expect("标记");
        history
            .mark_seen(HistoryKind::LocalHitokoto, "乙")
            .expect("标记");

        let mut manager = HitokotoManager::default();
        assert!(manager.pick_local(&paths, &history));
        assert_eq!(manager.pending.as_deref(), Some("丙"));
        assert!(history.is_seen(HistoryKind::LocalHitokoto, "丙"));

        // 全部看过：清空记录并重新开始
        assert!(manager.pick_local(&paths, &history));
        let picked = manager.pending.clone().expect("新句子");
        assert!(["甲", "乙", "丙"].contains(&picked.as_str()));
        assert_eq!(history.seen_count(HistoryKind::LocalHitokoto), 1);
    }

    #[test]
    fn local_pick_avoids_repeating_current() {
        let paths = temp_paths("pick-current");
        let dir = paths.data_sub("hitokoto");
        fs::write(dir.join("a.txt"), "甲\n乙\n").expect("写入");
        let history = History::new(paths.clone());

        let mut manager = HitokotoManager {
            current: "甲".to_string(),
            ..HitokotoManager::default()
        };
        assert!(manager.pick_local(&paths, &history));
        assert_eq!(manager.pending.as_deref(), Some("乙"));
    }
}
