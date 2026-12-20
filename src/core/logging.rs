//! 日志服务：`log` 门面 + 文件输出。
//!
//! 每次启动创建一个 `log\年-月-日_时-分-秒.log`，写入失败只影响日志本身。
//! 日志关闭时完全不创建/写入文件。

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use chrono::{Local, NaiveDateTime};
use log::{LevelFilter, Log, Metadata, Record};

use super::VERSION;
use super::config::LogConfig;
use super::paths::Paths;

/// 日志文件名的时间格式（也是保留天数清理的匹配规则）。
const STAMP_FORMAT: &str = "%Y-%m-%d_%H-%M-%S";

/// 运行时状态。
struct State {
    enabled: bool,
    level: LevelFilter,
    file: Option<File>,
    path: Option<PathBuf>,
    paths: Option<Paths>,
    warned: bool,
}

/// 全局文件日志器。
struct Logger {
    state: Mutex<State>,
}

static LOGGER: Logger = Logger {
    state: Mutex::new(State {
        enabled: false,
        level: LevelFilter::Info,
        file: None,
        path: None,
        paths: None,
        warned: false,
    }),
};

impl Logger {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }
}

impl Log for Logger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        let state = self.state();
        state.enabled && metadata.level() <= state.level
    }

    fn log(&self, record: &Record<'_>) {
        let mut state = self.state();
        if !state.enabled || record.level() > state.level {
            return;
        }
        let Some(file) = state.file.as_mut() else {
            return;
        };
        let line = format!(
            "{} [{:<5}] {}：{}\n",
            Local::now().format("%Y-%m-%d %H:%M:%S%.3f"),
            record.level(),
            record.target(),
            record.args()
        );
        if file
            .write_all(line.as_bytes())
            .and_then(|()| file.flush())
            .is_err()
            && !state.warned
        {
            // 写入失败不影响程序运行，只记录一次状态避免反复尝试
            state.warned = true;
        }
    }

    fn flush(&self) {
        let mut state = self.state();
        if let Some(file) = state.file.as_mut() {
            let _ = file.flush();
        }
    }
}

/// 初始化日志：创建本次运行日志文件、清理过期日志、安装全局 logger。
///
/// 重复调用是安全的（不会重复安装 logger，仅重新配置状态）。
pub fn init(paths: &Paths, config: &LogConfig) -> anyhow::Result<()> {
    let _ = log::set_logger(&LOGGER);
    let level = config.level_filter();
    log::set_max_level(if config.enabled {
        level
    } else {
        LevelFilter::Off
    });

    cleanup_old_logs(paths, config.retention_days);

    {
        let mut state = LOGGER.state();
        state.paths = Some(paths.clone());
        state.level = level;
        state.enabled = config.enabled;
        state.warned = false;
        state.file = None;
        state.path = None;

        if config.enabled {
            match open_log_file(paths, "启动") {
                Ok((file, path)) => {
                    state.file = Some(file);
                    state.path = Some(path);
                }
                Err(err) => {
                    state.enabled = false;
                    log::set_max_level(LevelFilter::Off);
                    return Err(err);
                }
            }
        }
    }

    log::info!(
        "日志已初始化：级别 {}，保留 {} 天",
        config.level,
        config.retention_days
    );
    Ok(())
}

/// 运行期切换日志开关与级别。
pub fn reconfigure(config: &LogConfig) {
    let level = config.level_filter();
    log::set_max_level(if config.enabled {
        level
    } else {
        LevelFilter::Off
    });

    let mut state = LOGGER.state();
    state.level = level;
    state.enabled = config.enabled;

    if !config.enabled {
        state.file = None;
        state.path = None;
        return;
    }

    if state.file.is_none() {
        let Some(paths) = state.paths.clone() else {
            return;
        };
        match open_log_file(&paths, "重新启用日志") {
            Ok((file, path)) => {
                state.file = Some(file);
                state.path = Some(path);
            }
            Err(_) => {
                state.enabled = false;
                log::set_max_level(LevelFilter::Off);
            }
        }
    }
}

/// 当前日志文件路径（尚未创建时返回 `None`）。
///
/// 使用 `try_lock`：崩溃钩子可能在其他线程持有日志锁时调用本函数。
pub fn current_log_path() -> Option<PathBuf> {
    LOGGER
        .state
        .try_lock()
        .ok()
        .and_then(|state| state.path.clone())
}

/// 创建日志文件并写入启动行（启动行不受级别过滤影响）。
fn open_log_file(paths: &Paths, note: &str) -> anyhow::Result<(File, PathBuf)> {
    let dir = paths.log_dir();
    fs::create_dir_all(&dir).map_err(|err| anyhow::anyhow!("创建日志目录失败：{err}"))?;
    let path = dir.join(format!("{}.log", Local::now().format(STAMP_FORMAT)));
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|err| anyhow::anyhow!("创建日志文件 {} 失败：{err}", path.display()))?;

    let mode = if paths.is_portable() {
        "便携模式"
    } else {
        "用户目录回退"
    };
    let line = format!(
        "{} [INFO ] classtools：ClassTools {} {}，根目录 {}（{}）\n",
        Local::now().format("%Y-%m-%d %H:%M:%S%.3f"),
        VERSION,
        note,
        paths.root().display(),
        mode
    );
    let _ = file.write_all(line.as_bytes());
    let _ = file.flush();
    Ok((file, path))
}

/// 清理超过保留天数的历史日志（仅匹配日志命名规则的文件）。
fn cleanup_old_logs(paths: &Paths, retention_days: u32) {
    if retention_days == 0 {
        return;
    }
    let Ok(entries) = fs::read_dir(paths.log_dir()) else {
        return;
    };
    let now = Local::now().naive_local();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() || path.extension().and_then(|ext| ext.to_str()) != Some("log") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        let Some(stamp) = parse_log_stamp(stem) else {
            continue;
        };
        if (now - stamp).num_days() > i64::from(retention_days) {
            let _ = fs::remove_file(&path);
        }
    }
}

/// 解析日志文件名中的时间戳（不符合规则时返回 `None`）。
fn parse_log_stamp(stem: &str) -> Option<NaiveDateTime> {
    NaiveDateTime::parse_from_str(stem, STAMP_FORMAT).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_runtime_log_names_only() {
        assert!(parse_log_stamp("2026-12-20_22-10-01").is_some());
        assert!(parse_log_stamp("crash_2026-12-20_22-10-01").is_none());
        assert!(parse_log_stamp("random").is_none());
    }

    #[test]
    fn init_writes_startup_line() {
        let root = std::env::temp_dir().join(format!("classtools-log-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("创建测试目录");
        let paths = Paths::at(root);

        init(&paths, &LogConfig::default()).expect("初始化日志");
        log::info!("测试日志内容");
        log::logger().flush();

        let file = current_log_path().expect("日志文件路径");
        let text = fs::read_to_string(&file).expect("读取日志");
        assert!(text.contains("ClassTools"), "启动行缺失：{text}");
        assert!(text.contains("测试日志内容"), "日志内容缺失：{text}");

        // 关闭后不再写文件
        reconfigure(&LogConfig {
            enabled: false,
            ..LogConfig::default()
        });
        assert!(current_log_path().is_none());
    }
}
