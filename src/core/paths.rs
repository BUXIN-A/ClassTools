//! 统一路径服务。
//!
//! 运行期文件按以下约定组织（相对根目录）：
//!
//! ```text
//! config.json          配置文件
//! data\hitokoto\       本地一言（*.txt，UTF-8，每行一句）
//! data\article\        一文文章池（*.txt，空行分隔文章）
//! data\class\          班级名单数据源（*.csv / *.json）
//! data\fonts\          本地字体文件（ttf/otf/ttc/otc）
//! temp\                各模块临时文件与已看记录
//! log\                 运行日志与崩溃报告
//! ```
//!
//! 优先使用 exe 所在目录（便携模式）；该目录不可写时整体回退到
//! `%LOCALAPPDATA%\ClassTools\`，调用方无需关心差异。

use std::path::{Path, PathBuf};

/// 可写性探测使用的临时文件名。
const PROBE_FILE: &str = ".classtools_write_probe";

/// 路径服务：所有运行期路径的唯一解析入口。
#[derive(Clone, Debug)]
pub struct Paths {
    root: PathBuf,
    exe_dir: PathBuf,
    portable: bool,
}

impl Paths {
    /// 探测 exe 目录可写性并确定根目录，同时创建根目录。
    ///
    /// exe 目录可写时使用便携模式；否则回退到 `%LOCALAPPDATA%\ClassTools`。
    pub fn init() -> Self {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|path| path.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("."));
        let portable = is_dir_writable(&exe_dir);
        let root = if portable {
            exe_dir.clone()
        } else {
            fallback_root()
        };
        let paths = Self {
            root,
            exe_dir,
            portable,
        };
        let _ = std::fs::create_dir_all(paths.root());
        paths
    }

    /// 以指定目录作为根目录构造（用于测试或自定义布局）。
    pub fn at(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        Self {
            exe_dir: root.clone(),
            root,
            portable: false,
        }
    }

    /// 配置文件：`config.json`。
    pub fn config_file(&self) -> PathBuf {
        self.root.join("config.json")
    }

    /// exe 所在目录（便携模式的候选目录）。
    pub fn exe_dir(&self) -> &Path {
        &self.exe_dir
    }

    /// 实际生效的根目录。
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// 是否处于便携模式（exe 目录可写）。
    pub fn is_portable(&self) -> bool {
        self.portable
    }

    /// 数据目录 `data\`。
    pub fn data_dir(&self) -> PathBuf {
        self.root.join("data")
    }

    /// 数据子目录，例如 `data_sub("fonts")` → `data\fonts`。
    pub fn data_sub(&self, name: &str) -> PathBuf {
        self.data_dir().join(name)
    }

    /// 临时目录 `temp\`。
    pub fn temp_dir(&self) -> PathBuf {
        self.root.join("temp")
    }

    /// 临时子目录，例如 `temp_sub("article")` → `temp\article`。
    pub fn temp_sub(&self, name: &str) -> PathBuf {
        self.temp_dir().join(name)
    }

    /// 日志目录 `log\`。
    pub fn log_dir(&self) -> PathBuf {
        self.root.join("log")
    }

    /// 本地字体目录 `data\fonts\`。
    pub fn fonts_dir(&self) -> PathBuf {
        self.data_sub("fonts")
    }

    /// 创建全部运行期目录（已存在则跳过，不覆盖任何文件）。
    pub fn ensure_all(&self) -> anyhow::Result<()> {
        for dir in [
            self.data_dir(),
            self.data_sub("hitokoto"),
            self.data_sub("article"),
            self.data_sub("class"),
            self.data_sub("fonts"),
            self.temp_dir(),
            self.log_dir(),
        ] {
            std::fs::create_dir_all(&dir)
                .map_err(|err| anyhow::anyhow!("创建目录 {} 失败：{err}", dir.display()))?;
        }
        Ok(())
    }
}

/// 判断目录是否可写：写入探测文件后立即删除。
fn is_dir_writable(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    let probe = dir.join(PROBE_FILE);
    match std::fs::write(&probe, b"probe") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// exe 目录不可写时的根目录：`%LOCALAPPDATA%\ClassTools`。
fn fallback_root() -> PathBuf {
    if let Some(dir) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(dir).join("ClassTools");
    }
    if let Some(dir) = std::env::var_os("APPDATA") {
        return PathBuf::from(dir).join("ClassTools");
    }
    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("ClassTools")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 在系统临时目录下准备一个独立根目录。
    fn temp_paths(name: &str) -> Paths {
        let root =
            std::env::temp_dir().join(format!("classtools-paths-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("创建测试目录");
        Paths::at(root)
    }

    #[test]
    fn init_uses_exe_dir_when_writable() {
        // 测试进程的 exe 目录位于 target\debug，必然可写
        let paths = Paths::init();
        assert!(paths.is_portable(), "exe 目录可写时应为便携模式");
        assert_eq!(paths.root(), paths.exe_dir());
        assert!(paths.root().is_dir());
    }

    #[test]
    fn sub_directories_follow_schema() {
        let paths = temp_paths("layout");
        assert_eq!(paths.config_file(), paths.root().join("config.json"));
        assert_eq!(paths.data_sub("fonts"), paths.data_dir().join("fonts"));
        assert_eq!(paths.temp_sub("article"), paths.temp_dir().join("article"));
        assert_eq!(paths.fonts_dir(), paths.data_dir().join("fonts"));
        assert_eq!(paths.log_dir(), paths.root().join("log"));
    }

    #[test]
    fn ensure_all_creates_expected_directories() {
        let paths = temp_paths("ensure");
        paths.ensure_all().expect("创建目录");
        for dir in [
            paths.data_sub("hitokoto"),
            paths.data_sub("article"),
            paths.data_sub("class"),
            paths.data_sub("fonts"),
            paths.temp_dir(),
            paths.log_dir(),
        ] {
            assert!(dir.is_dir(), "目录未创建：{}", dir.display());
        }
        // 重复调用不应失败
        paths.ensure_all().expect("重复创建目录");
    }

    #[test]
    fn fallback_root_is_named_classtools() {
        let root = fallback_root();
        assert_eq!(
            root.file_name().and_then(|n| n.to_str()),
            Some("ClassTools")
        );
    }

    #[test]
    fn missing_directory_is_not_writable() {
        let missing = std::env::temp_dir().join("classtools-not-exist-dir");
        assert!(!is_dir_writable(&missing));
    }
}
