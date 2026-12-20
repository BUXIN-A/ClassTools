//! 旧版运行数据迁移。
//!
//! v2.3.5 及更早版本把数据放在程序目录下的 `article\`、`hitokoto\`、`fonts\`、
//! `temp\`；v3.0.0 起统一为 `data\` 与 `temp\` 结构。首次运行时把旧文件
//! **复制**到新位置（原文件保留，用户可自行删除）：
//!
//! ```text
//! article\*.txt            → data\article\
//! hitokoto\*.txt           → data\hitokoto\
//! fonts\*                  → data\fonts\
//! temp\article.txt         → temp\article\seen.txt
//! temp\hitokoto_local.txt  → temp\countdown\hitokoto_local.txt
//! temp\hitokoto_network.txt→ temp\countdown\hitokoto_network.txt
//! ```
//!
//! 旧 `temp\week_state.json` 不迁移：新旧格式不同，由星期选择器重新生成。
//!
//! 迁移完成后写入标记 `temp\legacy_migration.done`（含时间与统计），
//! 之后启动不再扫描旧目录；任何失败都只记警告，不阻断启动。

use std::fs;
use std::path::{Path, PathBuf};

use chrono::Local;

use super::paths::Paths;

/// 迁移完成标记文件名（位于 `temp\`）。
pub const MARKER_FILE: &str = "legacy_migration.done";

/// 迁移结果。
#[derive(Clone, Debug, Default)]
pub struct MigrationReport {
    /// 本次是否实际执行了扫描与复制（标记已存在时为 `false`）。
    pub ran: bool,
    /// 成功复制的文件数。
    pub copied: usize,
    /// 因目标已存在而跳过的文件数。
    pub skipped: usize,
    /// 需要写入日志的警告（失败不中断迁移）。
    pub warnings: Vec<String>,
}

/// 把旧版目录中的运行数据复制到新目录结构。
///
/// 幂等：`temp\legacy_migration.done` 存在时直接返回 `ran = false`；
/// 无任何旧数据时也会写标记，避免每次启动重复扫描。
pub fn migrate_legacy_data(paths: &Paths) -> MigrationReport {
    let marker = paths.temp_dir().join(MARKER_FILE);
    if marker.is_file() {
        return MigrationReport::default();
    }

    let mut report = MigrationReport {
        ran: true,
        ..MigrationReport::default()
    };
    let legacy = paths.exe_dir();

    // 旧目录 → 新数据目录（仅复制文件，保留文件名）
    for (dir, target) in [
        ("article", paths.data_sub("article")),
        ("hitokoto", paths.data_sub("hitokoto")),
        ("fonts", paths.data_sub("fonts")),
    ] {
        copy_dir_files(&legacy.join(dir), &target, &mut report);
    }

    // 旧临时记录文件 → 新历史记录路径
    for (from, to) in [
        (
            legacy.join("temp").join("article.txt"),
            paths.temp_sub("article").join("seen.txt"),
        ),
        (
            legacy.join("temp").join("hitokoto_local.txt"),
            paths.temp_sub("countdown").join("hitokoto_local.txt"),
        ),
        (
            legacy.join("temp").join("hitokoto_network.txt"),
            paths.temp_sub("countdown").join("hitokoto_network.txt"),
        ),
    ] {
        copy_file(&from, &to, &mut report);
    }

    write_marker(&marker, &mut report);
    report
}

/// 复制目录下的全部普通文件（子目录跳过），目标已存在则跳过。
fn copy_dir_files(from: &Path, to: &Path, report: &mut MigrationReport) {
    if !from.is_dir() {
        return;
    }
    let Ok(entries) = fs::read_dir(from) else {
        report
            .warnings
            .push(format!("旧数据迁移：读取目录 {} 失败", from.display()));
        return;
    };
    // 排序后复制，保证日志与计数稳定
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .collect();
    files.sort();
    for file in files {
        let Some(name) = file.file_name() else {
            continue;
        };
        copy_file(&file, &to.join(name), report);
    }
}

/// 复制单个文件，目标已存在时跳过；失败只记警告。
fn copy_file(from: &Path, to: &Path, report: &mut MigrationReport) {
    if !from.is_file() {
        return;
    }
    if to.exists() {
        report.skipped += 1;
        return;
    }
    if let Some(parent) = to.parent() {
        if let Err(err) = fs::create_dir_all(parent) {
            report.warnings.push(format!(
                "旧数据迁移：创建目录 {} 失败：{err}",
                parent.display()
            ));
            return;
        }
    }
    match fs::copy(from, to) {
        Ok(_) => report.copied += 1,
        Err(err) => report.warnings.push(format!(
            "旧数据迁移：复制 {} → {} 失败：{err}",
            from.display(),
            to.display()
        )),
    }
}

/// 写入完成标记（失败只记警告，下次启动会重新扫描）。
fn write_marker(marker: &Path, report: &mut MigrationReport) {
    let text = format!(
        "ClassTools 旧数据迁移完成\n时间：{}\n复制：{}\n跳过：{}\n警告：{}\n",
        Local::now().format("%Y-%m-%d %H:%M:%S"),
        report.copied,
        report.skipped,
        report.warnings.len()
    );
    if let Some(parent) = marker.parent() {
        if let Err(err) = fs::create_dir_all(parent) {
            report.warnings.push(format!(
                "旧数据迁移：创建目录 {} 失败：{err}",
                parent.display()
            ));
            return;
        }
    }
    if let Err(err) = fs::write(marker, text) {
        report.warnings.push(format!(
            "旧数据迁移：写入标记 {} 失败：{err}",
            marker.display()
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 在系统临时目录下准备一个独立根目录（根目录同时作为 exe 目录）。
    fn temp_paths(name: &str) -> Paths {
        let root = std::env::temp_dir().join(format!(
            "classtools-migrate-{}-{}",
            name,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("创建测试目录");
        Paths::at(root)
    }

    /// 写入测试文件（自动创建父目录）。
    fn write(path: &Path, text: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("创建父目录");
        }
        fs::write(path, text).expect("写入测试文件");
    }

    fn read(path: &Path) -> String {
        fs::read_to_string(path).unwrap_or_else(|err| panic!("读取 {} 失败：{err}", path.display()))
    }

    #[test]
    fn copies_legacy_directories_and_temp_files() {
        let paths = temp_paths("copy");
        let legacy = paths.exe_dir();
        write(
            &legacy.join("article").join("poem.txt"),
            "文章一\n\n文章二\n",
        );
        write(&legacy.join("hitokoto").join("local.txt"), "一言一句\n");
        write(&legacy.join("fonts").join("song.ttf"), "font");
        write(&legacy.join("temp").join("article.txt"), "seen\n");
        write(&legacy.join("temp").join("hitokoto_local.txt"), "local\n");
        write(&legacy.join("temp").join("hitokoto_network.txt"), "net\n");
        // 旧星期状态不迁移；子目录不参与复制
        write(&legacy.join("temp").join("week_state.json"), "{}");
        fs::create_dir_all(legacy.join("article").join("sub")).expect("创建子目录");

        let report = migrate_legacy_data(&paths);
        assert!(report.ran, "首次调用应执行迁移");
        assert_eq!(report.copied, 6, "复制数量不符：{:?}", report.warnings);
        assert_eq!(report.skipped, 0);
        assert!(
            report.warnings.is_empty(),
            "不应有警告：{:?}",
            report.warnings
        );

        // 目录映射
        assert_eq!(
            read(&paths.data_sub("article").join("poem.txt")),
            "文章一\n\n文章二\n"
        );
        assert_eq!(
            read(&paths.data_sub("hitokoto").join("local.txt")),
            "一言一句\n"
        );
        assert_eq!(read(&paths.fonts_dir().join("song.ttf")), "font");
        // 单文件映射
        assert_eq!(read(&paths.temp_sub("article").join("seen.txt")), "seen\n");
        assert_eq!(
            read(&paths.temp_sub("countdown").join("hitokoto_local.txt")),
            "local\n"
        );
        assert_eq!(
            read(&paths.temp_sub("countdown").join("hitokoto_network.txt")),
            "net\n"
        );
        // 旧星期状态不迁移
        assert!(!paths.temp_sub("countdown").join("week_state.json").exists());
        assert!(!paths.temp_sub("article").join("week_state.json").exists());
        // 原目录保留
        assert!(legacy.join("article").join("poem.txt").is_file());

        // 标记已写入并包含统计
        let marker = paths.temp_dir().join(MARKER_FILE);
        let text = read(&marker);
        assert!(text.contains("复制：6"), "标记内容缺失统计：{text}");
        assert!(text.contains("时间："), "标记内容缺失时间：{text}");
    }

    #[test]
    fn existing_targets_are_not_overwritten() {
        let paths = temp_paths("skip");
        let legacy = paths.exe_dir();
        write(&legacy.join("hitokoto").join("local.txt"), "旧内容\n");
        write(&paths.data_sub("hitokoto").join("local.txt"), "新内容\n");

        let report = migrate_legacy_data(&paths);
        assert_eq!(report.copied, 0);
        assert_eq!(report.skipped, 1);
        assert_eq!(
            read(&paths.data_sub("hitokoto").join("local.txt")),
            "新内容\n",
            "目标已存在时不应覆盖"
        );
    }

    #[test]
    fn marker_prevents_rescan() {
        let paths = temp_paths("marker");
        write(&paths.exe_dir().join("article").join("a.txt"), "a");

        let first = migrate_legacy_data(&paths);
        assert!(first.ran);
        assert_eq!(first.copied, 1);

        // 新增旧文件后再次调用：标记生效，不再复制
        write(&paths.exe_dir().join("article").join("b.txt"), "b");
        let second = migrate_legacy_data(&paths);
        assert!(!second.ran, "标记存在时不应重复扫描");
        assert_eq!(second.copied, 0);
        assert_eq!(second.skipped, 0);
        assert!(!paths.data_sub("article").join("b.txt").exists());
    }

    #[test]
    fn writes_marker_without_legacy_data() {
        let paths = temp_paths("empty");
        let report = migrate_legacy_data(&paths);
        assert!(report.ran);
        assert_eq!(report.copied, 0);
        assert_eq!(report.skipped, 0);
        assert!(report.warnings.is_empty());
        assert!(
            paths.temp_dir().join(MARKER_FILE).is_file(),
            "无旧数据也应写标记"
        );

        // 标记生效后直接返回
        assert!(!migrate_legacy_data(&paths).ran);
    }
}
