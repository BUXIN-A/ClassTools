//! 配置服务（`schemaVersion = 3`）。
//!
//! 配置按分组保存：`log`、`update`、`temp` 为全局服务配置，
//! `modules.<id>` 为各模块自己的配置对象（互不影响）。
//! 读取到旧版（`schemaVersion = 2`）配置时自动迁移，迁移前备份为
//! `config.v2.backup.json`；文件损坏时改名为 `config.invalid.json` 并回退默认值。

use std::collections::BTreeMap;
use std::fs;

use log::LevelFilter;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

use super::paths::Paths;

/// 当前配置结构版本。
pub const SCHEMA_VERSION: u32 = 3;

/// 旧版配置备份文件名。
pub const V2_BACKUP_FILE: &str = "config.v2.backup.json";

/// 损坏配置的备份文件名。
pub const INVALID_BACKUP_FILE: &str = "config.invalid.json";

/// 循环单位（与旧版字符串保持一致）。
const CYCLE_UNITS: [&str; 7] = ["none", "year", "month", "day", "hour", "minute", "second"];

// ---------------------------------------------------------------------------
// 全局分组配置
// ---------------------------------------------------------------------------

/// 日志配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LogConfig {
    /// 是否启用日志。
    pub enabled: bool,
    /// 级别：`error` / `warn` / `info` / `debug`。
    pub level: String,
    /// 日志保留天数。
    #[serde(alias = "retentionDays")]
    pub retention_days: u32,
}

impl Default for LogConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            level: "info".to_string(),
            retention_days: 7,
        }
    }
}

impl LogConfig {
    /// 转换为 `log` 门面的级别过滤值，未知值按 `info` 处理。
    pub fn level_filter(&self) -> LevelFilter {
        match self.level.trim().to_ascii_lowercase().as_str() {
            "error" => LevelFilter::Error,
            "warn" => LevelFilter::Warn,
            "debug" => LevelFilter::Debug,
            _ => LevelFilter::Info,
        }
    }

    /// 规范化级别字符串，非法值回退 `info` 并给出警告。
    fn normalize(&mut self, warnings: &mut Vec<String>) {
        let level = self.level.trim().to_ascii_lowercase();
        if matches!(level.as_str(), "error" | "warn" | "info" | "debug") {
            self.level = level;
        } else {
            warnings.push(format!("配置: 日志级别“{}”无效，已改为 info", self.level));
            self.level = "info".to_string();
        }
    }
}

/// 更新配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateConfig {
    /// 是否启用镜像线路。
    pub mirror_enabled: bool,
    /// 镜像前缀，例如 `https://gh-proxy.com/`。
    #[serde(alias = "mirrorPrefix")]
    pub mirror_prefix: String,
}

impl Default for UpdateConfig {
    fn default() -> Self {
        Self {
            mirror_enabled: true,
            mirror_prefix: "https://gh-proxy.com/".to_string(),
        }
    }
}

/// 临时数据（历史记录）清理配置，语义沿用旧版。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TempConfig {
    /// 清理模式：`count`（按项数）或 `size`（按文件大小）。
    #[serde(alias = "cleanupMode")]
    pub cleanup_mode: String,
    /// 大小单位：`MB` 或 `GB`。
    #[serde(alias = "sizeUnit")]
    pub size_unit: String,
    /// 一文记录上限（项数，或 MB/GB 数值）。
    #[serde(alias = "articleLimit")]
    pub article_limit: u32,
    /// 一言记录上限（项数，或 MB/GB 数值）。
    #[serde(alias = "hitokotoLimit")]
    pub hitokoto_limit: u32,
    /// 达到上限后的处理方式：`clear`（清空全部）或 `oldest`（删除最早 N 项）。
    #[serde(alias = "trimMode")]
    pub trim_mode: String,
    /// 删除最早多少项。
    #[serde(alias = "trimCount")]
    pub trim_count: u32,
}

impl Default for TempConfig {
    fn default() -> Self {
        Self {
            cleanup_mode: "count".to_string(),
            size_unit: "MB".to_string(),
            article_limit: 5000,
            hitokoto_limit: 5000,
            trim_mode: "clear".to_string(),
            trim_count: 100,
        }
    }
}

impl TempConfig {
    /// 按项数清理时的上限。
    pub fn limit_of(&self, article: bool) -> u64 {
        u64::from(if article {
            self.article_limit
        } else {
            self.hitokoto_limit
        })
    }

    /// 按大小清理时的上限（字节）。
    pub fn limit_bytes_of(&self, article: bool) -> u64 {
        let unit: u64 = if self.size_unit.eq_ignore_ascii_case("GB") {
            1024 * 1024 * 1024
        } else {
            1024 * 1024
        };
        self.limit_of(article).saturating_mul(unit)
    }

    /// 数量上限（项）：按大小模式时返回 0，由调用方改用字节上限。
    pub fn count_limit(&self, article: bool) -> Option<u64> {
        (self.cleanup_mode == "count").then(|| self.limit_of(article))
    }

    /// 大小上限（字节）：仅按大小模式有效。
    pub fn size_limit(&self, article: bool) -> Option<u64> {
        (self.cleanup_mode == "size").then(|| self.limit_bytes_of(article))
    }

    /// 规范化枚举字符串与数值范围，非法值回退默认并给出警告。
    fn normalize(&mut self, warnings: &mut Vec<String>) {
        let cleanup = self.cleanup_mode.trim().to_ascii_lowercase();
        if matches!(cleanup.as_str(), "count" | "size") {
            self.cleanup_mode = cleanup;
        } else {
            warnings.push(format!(
                "配置: 临时数据清理模式“{}”无效，已改为 count",
                self.cleanup_mode
            ));
            self.cleanup_mode = "count".to_string();
        }

        let unit = self.size_unit.trim().to_ascii_uppercase();
        if matches!(unit.as_str(), "MB" | "GB") {
            self.size_unit = unit;
        } else {
            warnings.push(format!("配置: 大小单位“{}”无效，已改为 MB", self.size_unit));
            self.size_unit = "MB".to_string();
        }

        let trim = self.trim_mode.trim().to_ascii_lowercase();
        if matches!(trim.as_str(), "clear" | "oldest") {
            self.trim_mode = trim;
        } else {
            warnings.push(format!(
                "配置: 临时数据处理方式“{}”无效，已改为 clear",
                self.trim_mode
            ));
            self.trim_mode = "clear".to_string();
        }

        self.article_limit = self.article_limit.clamp(1, 10_000_000);
        self.hitokoto_limit = self.hitokoto_limit.clamp(1, 10_000_000);
        self.trim_count = self.trim_count.clamp(1, 100_000);
    }
}

/// 应用配置（`config.json` 根对象）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AppConfig {
    #[serde(alias = "schema_version")]
    pub schema_version: u32,
    pub log: LogConfig,
    pub update: UpdateConfig,
    pub temp: TempConfig,
    /// 各模块配置，键为模块 id（snake_case）。
    pub modules: BTreeMap<String, Value>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            log: LogConfig::default(),
            update: UpdateConfig::default(),
            temp: TempConfig::default(),
            modules: default_modules(),
        }
    }
}

impl AppConfig {
    /// 默认配置。
    pub fn defaults() -> Self {
        Self::default()
    }

    /// 读取配置，返回配置与需要写入日志的警告列表。
    ///
    /// - 文件不存在：写入默认配置
    /// - 非法 JSON：改名为 `config.invalid.json`，使用默认配置
    /// - `schemaVersion = 2`：备份后自动迁移
    /// - 未知版本：使用默认配置
    pub fn load(paths: &Paths) -> (Self, Vec<String>) {
        let mut warnings: Vec<String> = Vec::new();
        let file = paths.config_file();

        let text = match fs::read(&file) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                let config = Self::default();
                if let Err(err) = config.save(paths) {
                    warnings.push(format!("配置: 写入默认配置失败：{err}"));
                }
                return (config, warnings);
            }
            Err(err) => {
                warnings.push(format!(
                    "配置: 读取 {} 失败（{err}），使用默认配置",
                    file.display()
                ));
                return (Self::default(), warnings);
            }
        };

        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let root: Value = match serde_json::from_str(text) {
            Ok(value) => value,
            Err(err) => {
                warnings.push(format!(
                    "配置: config.json 不是合法 JSON（{err}），已改用默认配置"
                ));
                let invalid = paths.root().join(INVALID_BACKUP_FILE);
                let _ = fs::remove_file(&invalid);
                if let Err(err) = fs::rename(&file, &invalid) {
                    warnings.push(format!(
                        "配置: 备份损坏配置到 {} 失败：{err}",
                        invalid.display()
                    ));
                }
                let config = Self::default();
                if let Err(err) = config.save(paths) {
                    warnings.push(format!("配置: 写入默认配置失败：{err}"));
                }
                return (config, warnings);
            }
        };

        let version = root
            .get("schemaVersion")
            .and_then(Value::as_u64)
            .unwrap_or_default() as u32;

        let mut need_save = false;
        let mut config = match version {
            SCHEMA_VERSION => match serde_json::from_value::<Self>(root.clone()) {
                Ok(config) => config,
                Err(err) => {
                    warnings.push(format!("配置: 结构解析失败（{err}），使用默认配置"));
                    Self::default()
                }
            },
            2 => {
                let backup = paths.root().join(V2_BACKUP_FILE);
                let _ = fs::remove_file(&backup);
                match fs::copy(&file, &backup) {
                    Ok(_) => {
                        warnings.push(format!("配置: 已将旧版配置备份为 {}", backup.display()))
                    }
                    Err(err) => warnings.push(format!("配置: 旧版配置备份失败（{err}），继续迁移")),
                }
                warnings.push("配置: 已从 schemaVersion 2 迁移到 3".to_string());
                need_save = true;
                migrate_v2(&root, &mut warnings)
            }
            other => {
                warnings.push(format!(
                    "配置: 未知的 schemaVersion（{other}），已改用默认配置"
                ));
                need_save = true;
                Self::default()
            }
        };

        config.schema_version = SCHEMA_VERSION;
        config.log.normalize(&mut warnings);
        config.temp.normalize(&mut warnings);
        merge_default_modules(&mut config);

        if need_save {
            if let Err(err) = config.save(paths) {
                warnings.push(format!("配置: 迁移后保存失败：{err}"));
            }
        }
        (config, warnings)
    }

    /// 保存配置：先写 `config.json.tmp`，再原子替换 `config.json`。
    pub fn save(&self, paths: &Paths) -> anyhow::Result<()> {
        let file = paths.config_file();
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent).map_err(|err| anyhow::anyhow!("创建配置目录失败：{err}"))?;
        }
        let mut text = serde_json::to_string_pretty(self)
            .map_err(|err| anyhow::anyhow!("序列化配置失败：{err}"))?;
        text.push('\n');

        let tmp = paths.root().join("config.json.tmp");
        fs::write(&tmp, text.as_bytes())
            .map_err(|err| anyhow::anyhow!("写入临时配置失败：{err}"))?;

        match fs::rename(&tmp, &file) {
            Ok(()) => Ok(()),
            Err(first) => {
                // Windows 下目标文件被占用时 rename 可能失败：删除目标后重试一次
                let _ = fs::remove_file(&file);
                fs::rename(&tmp, &file).map_err(|second| {
                    anyhow::anyhow!("替换配置文件失败：{second}（首次错误：{first}）")
                })
            }
        }
    }

    /// 读取某模块的配置；缺失或反序列化失败时返回 `T::default()`。
    pub fn module<T>(&self, id: &str) -> T
    where
        T: DeserializeOwned + Default,
    {
        let Some(value) = self.modules.get(id) else {
            return T::default();
        };
        match serde_json::from_value(value.clone()) {
            Ok(config) => config,
            Err(err) => {
                log::warn!("模块配置 {id} 解析失败（{err}），已使用默认值");
                T::default()
            }
        }
    }

    /// 写入某模块的配置；序列化失败时记录警告且不修改原值。
    pub fn set_module<T>(&mut self, id: &str, value: &T)
    where
        T: Serialize,
    {
        match serde_json::to_value(value) {
            Ok(json) => {
                self.modules.insert(id.to_string(), json);
            }
            Err(err) => log::warn!("模块配置 {id} 序列化失败（{err}），未写入"),
        }
    }
}

// ---------------------------------------------------------------------------
// 默认模块配置
// ---------------------------------------------------------------------------

/// 全部模块的默认配置（键名 snake_case）。
pub fn default_modules() -> BTreeMap<String, Value> {
    let mut modules = BTreeMap::new();
    modules.insert(
        "countdown".to_string(),
        json!({
            "enabled": true,
            "title": "",
            "target": "2000-06-07 00:00:00",
            "cycle": "year",
            "include_start_day": false,
            "topmost": false,
            "anchor": "top-center",
            "offset_x": 0,
            "offset_y": 0,
            "format": "hms",
            "font": "",
            "font_size": 36,
            "background": "#14141E",
            "text_color": "#EBEBF5",
            "size_mode": "auto-fit",
            "width": 560,
            "height": 110,
            "radius": -1,
            "hitokoto": {
                "source": "both",
                "category": "",
                "refresh_sec": 60,
                "font": "",
                "bold": false
            }
        }),
    );
    modules.insert(
        "article".to_string(),
        json!({
            "enabled": true,
            "font": "",
            "font_size": 15,
            "background": "#14141E",
            "text_color": "#EBEBF5",
            "anchor": "center-right",
            "offset_x": -24,
            "offset_y": 0,
            "size_mode": "auto-height",
            "width": 380,
            "height": 480,
            "radius": 12,
            "topmost": false,
            "selector": "normal",
            "selectors": {}
        }),
    );
    modules.insert(
        "news".to_string(),
        json!({
            "enabled": false,
            "anchor": "top-left",
            "offset_x": 16,
            "offset_y": 16,
            "width": 320,
            "height": 300,
            "font_size": 12,
            "background": "#14141E",
            "text_color": "#EBEBF5",
            "topmost": true,
            "rotate_sec": 15,
            "scroll_sec": 5
        }),
    );
    modules.insert(
        "class_tools".to_string(),
        json!({
            "enabled": false,
            "ball": {
                "opacity": 0.9,
                "size": 64.0,
                "animation": true,
                "x": null,
                "y": null,
                "picker": true,
                "blackboard": true
            },
            "picker": {
                "source": "",
                "allow_repeat": true,
                "mode": "manual",
                "count": 1,
                "keep_result": true,
                "topmost": true,
                "filters": {}
            },
            "blackboard": {
                "background": "#20463A",
                "pen_color": "#FFFFFF",
                "pen_width": 4.0,
                "eraser_width": 24.0,
                "palm_mode": "area",
                "palm_area": 400.0
            }
        }),
    );
    modules
}

/// 单个模块的默认配置。
pub fn default_module(id: &str) -> Option<Value> {
    default_modules().remove(id)
}

/// 补齐缺失的模块配置（已有配置不覆盖）。
fn merge_default_modules(config: &mut AppConfig) {
    for (id, value) in default_modules() {
        config.modules.entry(id).or_insert(value);
    }
}

// ---------------------------------------------------------------------------
// 旧版（schemaVersion = 2）迁移
// ---------------------------------------------------------------------------

/// 把 v2 分组配置映射到 v3 结构。
fn migrate_v2(root: &Value, warnings: &mut Vec<String>) -> AppConfig {
    let mut config = AppConfig::default();
    let mut modules = default_modules();

    let basic = root.get("basic");
    let old_window = basic.and_then(|value| value.get("window"));
    let old_temp = basic.and_then(|value| value.get("temp"));
    let old_countdown = root.get("countdown");
    let old_hitokoto = root.get("hitokoto");
    let old_article = root.get("article");
    let old_layout = old_article.and_then(|value| value.get("layout"));

    // ---- 倒计时：窗口与目标 ----
    if let Some(countdown) = modules.get_mut("countdown").and_then(Value::as_object_mut) {
        if let Some(text) = string_at(basic, "title") {
            if !text.is_empty() {
                countdown.insert("title".to_string(), json!(text));
            }
        }
        if let Some(text) = string_at(basic, "targetTime") {
            countdown.insert("target".to_string(), json!(text));
        }
        if let Some(text) = string_at(basic, "cycle") {
            if CYCLE_UNITS.contains(&text) {
                countdown.insert("cycle".to_string(), json!(text));
            } else {
                warnings.push(format!("配置: 旧版循环单位“{text}”无效，已使用默认值"));
            }
        }
        if let Some(flag) = bool_at(basic, "includeStartDay") {
            countdown.insert("include_start_day".to_string(), json!(flag));
        }
        if let Some(flag) = bool_at(old_window, "topMost") {
            countdown.insert("topmost".to_string(), json!(flag));
        }
        if let Some(text) = string_at(old_window, "anchor") {
            countdown.insert("anchor".to_string(), json!(text));
        }
        if let Some(number) = int_at(old_window, "offsetX") {
            countdown.insert("offset_x".to_string(), json!(number));
        }
        if let Some(number) = int_at(old_window, "offsetY") {
            countdown.insert("offset_y".to_string(), json!(number));
        }

        // ---- 倒计时：外观 ----
        if let Some(text) = string_at(old_countdown, "displayFormat") {
            countdown.insert("format".to_string(), json!(format_from_v2(text)));
        }
        if let Some(text) = string_at(old_countdown, "font") {
            if !text.is_empty() {
                countdown.insert("font".to_string(), json!(text));
            }
        }
        if let Some(number) = int_at(old_countdown, "fontSize") {
            countdown.insert("font_size".to_string(), json!(number));
        }
        if let Some(text) = string_at(old_countdown, "backgroundColor") {
            countdown.insert("background".to_string(), json!(text));
        }
        if let Some(text) = string_at(old_countdown, "textColor") {
            countdown.insert("text_color".to_string(), json!(text));
        }
        if let Some(number) = int_at(old_countdown, "sizeMode") {
            countdown.insert(
                "size_mode".to_string(),
                json!(countdown_size_mode_from_v2(number)),
            );
        }
        if let Some(number) = int_at(old_countdown, "width") {
            countdown.insert("width".to_string(), json!(number));
        }
        if let Some(number) = int_at(old_countdown, "height") {
            countdown.insert("height".to_string(), json!(number));
        }
        if let Some(number) = int_at(old_countdown, "radius") {
            countdown.insert("radius".to_string(), json!(number));
        }
    }

    // ---- 一言 ----
    if let Some(hitokoto) = modules
        .get_mut("countdown")
        .and_then(Value::as_object_mut)
        .and_then(|countdown| countdown.get_mut("hitokoto"))
        .and_then(Value::as_object_mut)
    {
        if let Some(text) = string_at(old_hitokoto, "source") {
            if matches!(text, "local" | "network" | "both") {
                hitokoto.insert("source".to_string(), json!(text));
            } else {
                warnings.push(format!("配置: 旧版一言来源“{text}”无效，已使用默认值"));
            }
        }
        if let Some(text) = string_at(old_hitokoto, "category") {
            hitokoto.insert("category".to_string(), json!(text));
        }
        if let Some(number) = int_at(old_hitokoto, "refreshSec") {
            hitokoto.insert("refresh_sec".to_string(), json!(number));
        }
        if let Some(text) = string_at(old_hitokoto, "font") {
            if !text.is_empty() {
                hitokoto.insert("font".to_string(), json!(text));
            }
        }
        if let Some(flag) = bool_at(old_hitokoto, "bold") {
            hitokoto.insert("bold".to_string(), json!(flag));
        }
    }

    // ---- 一文 ----
    if let Some(article) = modules.get_mut("article").and_then(Value::as_object_mut) {
        if let Some(flag) = bool_at(old_article, "enabled") {
            article.insert("enabled".to_string(), json!(flag));
        }
        if let Some(text) = string_at(old_article, "font") {
            if !text.is_empty() {
                article.insert("font".to_string(), json!(text));
            }
        }
        if let Some(number) = int_at(old_article, "fontSize") {
            article.insert("font_size".to_string(), json!(number));
        }
        if let Some(text) = string_at(old_article, "backgroundColor") {
            article.insert("background".to_string(), json!(text));
        }
        if let Some(text) = string_at(old_article, "textColor") {
            article.insert("text_color".to_string(), json!(text));
        }
        if let Some(text) = string_at(old_layout, "anchor") {
            article.insert("anchor".to_string(), json!(text));
        }
        if let Some(number) = int_at(old_layout, "offsetX") {
            article.insert("offset_x".to_string(), json!(number));
        }
        if let Some(number) = int_at(old_layout, "offsetY") {
            article.insert("offset_y".to_string(), json!(number));
        }
        if let Some(text) = string_at(old_layout, "sizeMode") {
            if matches!(text, "auto-height" | "auto-fit" | "custom") {
                article.insert("size_mode".to_string(), json!(text));
            }
        }
        if let Some(number) = int_at(old_layout, "width") {
            article.insert("width".to_string(), json!(number));
        }
        if let Some(number) = int_at(old_layout, "height") {
            article.insert("height".to_string(), json!(number));
        }
        if let Some(flag) = bool_at(old_layout, "topMost") {
            article.insert("topmost".to_string(), json!(flag));
        }

        // 显示模块：仅 normal / week 内置，其余回退 normal
        if let Some(text) = string_at(old_article, "module") {
            let selector = if matches!(text, "normal" | "week") {
                text
            } else {
                warnings.push(format!("配置: 旧版一文模块“{text}”已不再支持，回退 normal"));
                "normal"
            };
            article.insert("selector".to_string(), json!(selector));
        }
        if let Some(selectors) = old_article
            .and_then(|value| value.get("modules"))
            .and_then(Value::as_object)
        {
            article.insert("selectors".to_string(), Value::Object(selectors.clone()));
        }
    }

    // ---- 临时数据 ----
    if old_temp.is_some() {
        if let Some(text) = string_at(old_temp, "cleanupMode") {
            config.temp.cleanup_mode = text.to_string();
        }
        if let Some(text) = string_at(old_temp, "sizeUnit") {
            config.temp.size_unit = text.to_string();
        }
        if let Some(number) = int_at(old_temp, "articleLimit") {
            config.temp.article_limit = clamp_u32(number, 1, 10_000_000);
        }
        if let Some(number) = int_at(old_temp, "hitokotoLimit") {
            config.temp.hitokoto_limit = clamp_u32(number, 1, 10_000_000);
        }
        if let Some(text) = string_at(old_temp, "trimMode") {
            config.temp.trim_mode = text.to_string();
        }
        if let Some(number) = int_at(old_temp, "trimCount") {
            config.temp.trim_count = clamp_u32(number, 1, 100_000);
        }
    }

    // 旧版 basic.autoStart 有意忽略：自启状态以注册表为准
    config.modules = modules;
    config
}

/// 旧版显示格式字符串 → 新版枚举。
fn format_from_v2(text: &str) -> &'static str {
    match text {
        "YYYY-MM-DD HH:MM:SS" => "full",
        "DDDD HH:MM:SS" => "days",
        _ => "hms",
    }
}

/// 旧版倒计时尺寸模式（0/1/2）→ 新版枚举。
fn countdown_size_mode_from_v2(value: i64) -> &'static str {
    match value {
        0 => "auto-height",
        2 => "custom",
        _ => "auto-fit",
    }
}

fn clamp_u32(value: i64, min: u32, max: u32) -> u32 {
    value.clamp(i64::from(min), i64::from(max)) as u32
}

/// 读取对象中的字符串字段。
fn string_at<'a>(node: Option<&'a Value>, key: &str) -> Option<&'a str> {
    node.and_then(|value| value.get(key))
        .and_then(Value::as_str)
}

/// 读取对象中的布尔字段。
fn bool_at(node: Option<&Value>, key: &str) -> Option<bool> {
    node.and_then(|value| value.get(key))
        .and_then(Value::as_bool)
}

/// 读取对象中的整数字段（兼容浮点写法）。
fn int_at(node: Option<&Value>, key: &str) -> Option<i64> {
    let value = node.and_then(|value| value.get(key))?;
    if let Some(number) = value.as_i64() {
        return Some(number);
    }
    if let Some(number) = value.as_u64() {
        return Some(number as i64);
    }
    value.as_f64().map(|number| number as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::paths::Paths;
    use std::path::PathBuf;

    /// 准备独立的测试根目录。
    fn temp_paths(name: &str) -> Paths {
        let root =
            std::env::temp_dir().join(format!("classtools-config-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("创建测试目录");
        Paths::at(root)
    }

    /// 一份真实的旧版（schemaVersion = 2）配置。
    const V2_SAMPLE: &str = r##"{
      "schemaVersion": 2,
      "basic": {
        "title": "高考",
        "targetTime": "2027-06-07 09:00:00",
        "cycle": "year",
        "includeStartDay": true,
        "autoStart": true,
        "window": { "anchor": "bottom-right", "offsetX": 12, "offsetY": -34, "topMost": true },
        "temp": {
          "cleanupMode": "size",
          "sizeUnit": "GB",
          "articleLimit": 1234,
          "hitokotoLimit": 4321,
          "trimMode": "oldest",
          "trimCount": 55
        }
      },
      "countdown": {
        "displayFormat": "DDDD HH:MM:SS",
        "font": "微软雅黑",
        "fontSize": 48,
        "backgroundColor": "#101018",
        "textColor": "#F0F0FA",
        "sizeMode": 2,
        "width": 700,
        "height": 150,
        "radius": 24
      },
      "hitokoto": {
        "source": "local",
        "category": "k",
        "refreshSec": 30,
        "font": "宋体",
        "bold": true
      },
      "article": {
        "enabled": false,
        "fontSize": 17,
        "font": "楷体",
        "backgroundColor": "#12121C",
        "textColor": "#E0E0EA",
        "module": "week",
        "layout": {
          "anchor": "center-left",
          "offsetX": -10,
          "offsetY": 20,
          "sizeMode": "custom",
          "width": 420,
          "height": 520,
          "topMost": true
        },
        "modules": { "normal": { "refreshSec": 120 }, "week": { "ranges": [] } }
      }
    }"##;

    #[test]
    fn migrate_v2_maps_all_groups() {
        let root: Value = serde_json::from_str(V2_SAMPLE).expect("解析样例");
        let mut warnings = Vec::new();
        let config = migrate_v2(&root, &mut warnings);

        let countdown = config.modules.get("countdown").expect("倒计时配置");
        assert_eq!(countdown["title"], json!("高考"));
        assert_eq!(countdown["target"], json!("2027-06-07 09:00:00"));
        assert_eq!(countdown["cycle"], json!("year"));
        assert_eq!(countdown["include_start_day"], json!(true));
        assert_eq!(countdown["topmost"], json!(true));
        assert_eq!(countdown["anchor"], json!("bottom-right"));
        assert_eq!(countdown["offset_x"], json!(12));
        assert_eq!(countdown["offset_y"], json!(-34));
        assert_eq!(countdown["format"], json!("days"));
        assert_eq!(countdown["font"], json!("微软雅黑"));
        assert_eq!(countdown["font_size"], json!(48));
        assert_eq!(countdown["background"], json!("#101018"));
        assert_eq!(countdown["text_color"], json!("#F0F0FA"));
        assert_eq!(countdown["size_mode"], json!("custom"));
        assert_eq!(countdown["width"], json!(700));
        assert_eq!(countdown["height"], json!(150));
        assert_eq!(countdown["radius"], json!(24));
        assert_eq!(countdown["hitokoto"]["source"], json!("local"));
        assert_eq!(countdown["hitokoto"]["category"], json!("k"));
        assert_eq!(countdown["hitokoto"]["refresh_sec"], json!(30));
        assert_eq!(countdown["hitokoto"]["font"], json!("宋体"));
        assert_eq!(countdown["hitokoto"]["bold"], json!(true));

        let article = config.modules.get("article").expect("一文配置");
        assert_eq!(article["enabled"], json!(false));
        assert_eq!(article["font_size"], json!(17));
        assert_eq!(article["font"], json!("楷体"));
        assert_eq!(article["background"], json!("#12121C"));
        assert_eq!(article["text_color"], json!("#E0E0EA"));
        assert_eq!(article["anchor"], json!("center-left"));
        assert_eq!(article["offset_x"], json!(-10));
        assert_eq!(article["offset_y"], json!(20));
        assert_eq!(article["size_mode"], json!("custom"));
        assert_eq!(article["width"], json!(420));
        assert_eq!(article["height"], json!(520));
        assert_eq!(article["topmost"], json!(true));
        assert_eq!(article["selector"], json!("week"));
        assert_eq!(article["selectors"]["normal"]["refreshSec"], json!(120));

        assert_eq!(config.temp.cleanup_mode, "size");
        assert_eq!(config.temp.size_unit, "GB");
        assert_eq!(config.temp.article_limit, 1234);
        assert_eq!(config.temp.hitokoto_limit, 4321);
        assert_eq!(config.temp.trim_mode, "oldest");
        assert_eq!(config.temp.trim_count, 55);

        // 旧版自启字段被忽略：配置中不再存在该字段
        let serialized = serde_json::to_string(&config).expect("序列化");
        assert!(!serialized.contains("autoStart"));
        assert!(!serialized.contains("auto_start"));
        // 新闻与班级工具使用默认值
        assert_eq!(config.modules["news"]["enabled"], json!(false));
        assert_eq!(config.modules["class_tools"]["enabled"], json!(false));
        assert!(warnings.is_empty(), "样例不应产生警告：{warnings:?}");
    }

    #[test]
    fn migrate_v2_falls_back_for_unknown_selector_and_format() {
        let root: Value = serde_json::from_str(
            r##"{
              "schemaVersion": 2,
              "basic": { "title": "", "targetTime": "2000-06-07 00:00:00", "cycle": "unknown" },
              "countdown": { "displayFormat": "something", "sizeMode": 0 },
              "hitokoto": { "source": "somewhere" },
              "article": { "module": "third-party" }
            }"##,
        )
        .expect("解析样例");
        let mut warnings = Vec::new();
        let config = migrate_v2(&root, &mut warnings);

        assert_eq!(config.modules["countdown"]["cycle"], json!("year"));
        assert_eq!(config.modules["countdown"]["format"], json!("hms"));
        assert_eq!(
            config.modules["countdown"]["size_mode"],
            json!("auto-height")
        );
        assert_eq!(
            config.modules["countdown"]["hitokoto"]["source"],
            json!("both")
        );
        assert_eq!(config.modules["article"]["selector"], json!("normal"));
        // title 为空时保留默认空标题
        assert_eq!(config.modules["countdown"]["title"], json!(""));
        assert_eq!(warnings.len(), 3, "应有 3 条回退警告：{warnings:?}");
    }

    #[test]
    fn load_migrates_v2_file_and_creates_backup() {
        let paths = temp_paths("migrate");
        fs::write(paths.config_file(), V2_SAMPLE).expect("写入旧配置");

        let (config, warnings) = AppConfig::load(&paths);
        assert_eq!(config.schema_version, SCHEMA_VERSION);
        assert_eq!(config.modules["countdown"]["title"], json!("高考"));
        assert!(
            warnings.iter().any(|line| line.contains("备份")),
            "应提示已备份：{warnings:?}"
        );

        // 备份文件存在且内容为旧版
        let backup = paths.root().join(V2_BACKUP_FILE);
        assert!(backup.is_file(), "旧版备份未生成");
        let backup_text = fs::read_to_string(&backup).expect("读取备份");
        assert!(backup_text.contains("schemaVersion"));

        // 迁移后写回的文件为 v3
        let text = fs::read_to_string(paths.config_file()).expect("读取新配置");
        assert!(text.contains("\"schemaVersion\": 3"));
        assert!(!text.contains("autoStart"));
    }

    #[test]
    fn load_creates_default_config_when_missing() {
        let paths = temp_paths("missing");
        assert!(!paths.config_file().exists());
        let (config, warnings) = AppConfig::load(&paths);
        assert!(warnings.is_empty(), "首次运行不应有警告：{warnings:?}");
        assert!(paths.config_file().is_file(), "应写入默认配置");
        assert!(config.modules.contains_key("countdown"));
        assert!(config.modules.contains_key("class_tools"));
    }

    #[test]
    fn load_invalid_json_falls_back_and_renames_file() {
        let paths = temp_paths("broken");
        fs::write(paths.config_file(), "{ this is not json").expect("写入损坏配置");

        let (config, warnings) = AppConfig::load(&paths);
        assert_eq!(config.schema_version, SCHEMA_VERSION);
        assert!(
            warnings.iter().any(|line| line.contains("不是合法 JSON")),
            "应提示 JSON 非法：{warnings:?}"
        );
        assert!(
            paths.root().join(INVALID_BACKUP_FILE).is_file(),
            "损坏配置应改名为 config.invalid.json"
        );
        assert!(paths.config_file().is_file(), "应重新写入默认配置");
    }

    #[test]
    fn save_and_load_roundtrip() {
        let paths = temp_paths("roundtrip");
        let mut config = AppConfig::default();
        config.log.level = "debug".to_string();
        config.log.retention_days = 14;
        config.update.mirror_enabled = false;
        config.temp.cleanup_mode = "size".to_string();
        config.temp.size_unit = "GB".to_string();
        config.temp.article_limit = 88;
        config.set_module("countdown", &json!({ "enabled": false, "font_size": 64 }));

        config.save(&paths).expect("保存配置");
        assert!(!paths.config_file().with_extension("json.tmp").exists());

        let (loaded, warnings) = AppConfig::load(&paths);
        assert!(warnings.is_empty(), "往返不应有警告：{warnings:?}");
        assert_eq!(loaded.log.level, "debug");
        assert_eq!(loaded.log.retention_days, 14);
        assert!(!loaded.update.mirror_enabled);
        assert_eq!(loaded.temp.cleanup_mode, "size");
        assert_eq!(loaded.temp.article_limit, 88);
        assert_eq!(loaded.modules["countdown"]["font_size"], json!(64));
        assert_eq!(
            serde_json::to_value(&config).expect("序列化"),
            serde_json::to_value(&loaded).expect("序列化")
        );
    }

    #[test]
    fn module_config_roundtrip_and_fallback() {
        #[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
        struct Demo {
            enabled: bool,
            name: String,
        }

        let mut config = AppConfig::default();
        config.set_module(
            "demo",
            &Demo {
                enabled: true,
                name: "示例".to_string(),
            },
        );
        assert_eq!(
            config.module::<Demo>("demo"),
            Demo {
                enabled: true,
                name: "示例".to_string(),
            }
        );

        // 缺失模块返回默认值
        assert_eq!(config.module::<Demo>("missing"), Demo::default());

        // 类型不匹配时返回默认值而不 panic
        config
            .modules
            .insert("demo".to_string(), json!({ "enabled": "不是布尔" }));
        assert_eq!(config.module::<Demo>("demo"), Demo::default());
    }

    #[test]
    fn temp_limits_convert_correctly() {
        let temp = TempConfig {
            cleanup_mode: "size".to_string(),
            size_unit: "MB".to_string(),
            article_limit: 2,
            ..TempConfig::default()
        };
        assert_eq!(temp.count_limit(true), None);
        assert_eq!(temp.size_limit(true), Some(2 * 1024 * 1024));

        let mut temp = TempConfig {
            cleanup_mode: "count".to_string(),
            hitokoto_limit: 42,
            ..TempConfig::default()
        };
        assert_eq!(temp.count_limit(false), Some(42));
        assert_eq!(temp.size_limit(false), None);
        temp.normalize(&mut Vec::new());
        assert_eq!(temp.cleanup_mode, "count");
    }

    #[test]
    fn invalid_enum_values_are_normalized() {
        let mut log = LogConfig {
            level: "TRACE".to_string(),
            ..LogConfig::default()
        };
        let mut warnings = Vec::new();
        log.normalize(&mut warnings);
        assert_eq!(log.level, "info");
        assert_eq!(warnings.len(), 1);

        let mut temp = TempConfig {
            cleanup_mode: "?".to_string(),
            size_unit: "kb".to_string(),
            trim_mode: "?".to_string(),
            article_limit: 0,
            hitokoto_limit: 99_999_999,
            trim_count: 0,
        };
        temp.normalize(&mut warnings);
        assert_eq!(temp.cleanup_mode, "count");
        assert_eq!(temp.size_unit, "MB");
        assert_eq!(temp.trim_mode, "clear");
        assert_eq!(temp.article_limit, 1);
        assert_eq!(temp.hitokoto_limit, 10_000_000);
        assert_eq!(temp.trim_count, 1);
    }

    #[test]
    fn default_module_returns_known_ids_only() {
        assert!(default_module("countdown").is_some());
        assert!(default_module("class_tools").is_some());
        assert!(default_module("unknown").is_none());
        // 默认目标时间与需求一致
        let countdown = default_module("countdown").expect("默认倒计时配置");
        assert_eq!(countdown["target"], json!("2000-06-07 00:00:00"));
        assert_eq!(countdown["hitokoto"]["refresh_sec"], json!(60));
    }

    #[test]
    fn config_file_name_is_config_json() {
        let paths = Paths::at(PathBuf::from("C:\\demo"));
        assert_eq!(paths.config_file(), PathBuf::from("C:\\demo\\config.json"));
    }
}
