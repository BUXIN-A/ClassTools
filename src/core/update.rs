//! 自动更新服务：版本比较、GitHub Release 查询、zip 下载校验与安装辅助脚本。
//!
//! 组成：
//! 1. 版本：语义化版本解析与比较（支持 `v` 前缀、1~3 段、预发布标记）；
//! 2. 查询：拉取最新 Release，比较版本后返回是否需要更新（失败时给出中文原因）；
//! 3. 下载：保存到系统“下载”文件夹，直连/镜像可选，完成后校验大小与 zip 完整性；
//! 4. 安装：生成纯 ASCII 的 PowerShell 脚本，等待本进程退出后解压覆盖并重启；
//! 5. 清理：启动时删除上次更新遗留的 `*.old` 备份。
//!
//! 网络请求统一走 [`HttpClient`]（UA `ClassTools/<版本>`、连接 5 秒、总超时 15 秒），
//! Release 查询为 GitHub API，附加 `Accept: application/vnd.github+json`，
//! 响应体上限 2MB。

use std::cmp::Ordering;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};

use serde::Deserialize;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Threading::{CREATE_NO_WINDOW, DETACHED_PROCESS};
use windows::Win32::UI::Shell::{FOLDERID_Downloads, KNOWN_FOLDER_FLAG, SHGetKnownFolderPath};

use super::VERSION;
use super::http::{DownloadOutcome, HttpClient, mirror_url};

/// 仓库所有者（Task 12 改名后需与此处及 `Cargo.toml` 的 repository 保持一致）。
pub const REPO_OWNER: &str = "BUXIN-A";
/// 仓库名称。
pub const REPO_NAME: &str = "ClassTools";
/// 仓库主页地址。
pub const REPOSITORY_URL: &str = "https://github.com/BUXIN-A/ClassTools";
/// 最新 Release 查询地址（由仓库常量派生）。
pub const API_LATEST_URL: &str = "https://api.github.com/repos/BUXIN-A/ClassTools/releases/latest";
/// 发布页地址（由仓库常量派生）。
pub const RELEASES_URL: &str = "https://github.com/BUXIN-A/ClassTools/releases";

/// Release 查询响应体上限：2MB。
pub const MAX_RELEASE_BYTES: u64 = 2 * 1024 * 1024;

/// zip 校验：允许的最大条目数。
pub const ZIP_MAX_ENTRIES: usize = 5000;
/// zip 校验：解压总量上限（512MB）。
pub const ZIP_MAX_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
/// zip 校验：单条目解压上限（128MB）。
pub const ZIP_MAX_ENTRY_BYTES: u64 = 128 * 1024 * 1024;

/// 辅助脚本文件名。
const INSTALL_SCRIPT_NAME: &str = "install.ps1";
/// 辅助脚本日志文件名。
const INSTALL_LOG_NAME: &str = "classtools_update.log";

// ---------------------------------------------------------------------------
// 版本解析与比较
// ---------------------------------------------------------------------------

/// 解析后的版本号。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Version {
    /// 主版本号 `[大, 小, 补丁]`，缺失段补 0。
    pub numbers: [u64; 3],
    /// 预发布标识（`-` 之后的部分），空字符串表示正式版。
    pub pre: String,
}

impl Version {
    /// 是否为预发布版本。
    pub fn is_prerelease(&self) -> bool {
        !self.pre.is_empty()
    }
}

/// 解析版本号，非法文本返回 `None`（不 panic）。
///
/// 支持 `v` / `V` 前缀、1~3 段数字、`-` 后的预发布标识与 `+` 后的构建元数据；
/// 段内只取开头的数字，无法解析的段按 0 处理。
pub fn parse_version(text: &str) -> Option<Version> {
    let text = text.trim();
    let text = text
        .strip_prefix('v')
        .or_else(|| text.strip_prefix('V'))
        .unwrap_or(text)
        .trim();
    if text.is_empty() {
        return None;
    }

    // 忽略构建元数据
    let core = text.split('+').next().unwrap_or(text);
    let (main, pre) = match core.split_once('-') {
        Some((main, pre)) => (main, pre),
        None => (core, ""),
    };

    let mut numbers = [0u64; 3];
    let mut parsed_any = false;
    for (index, segment) in main.split('.').take(numbers.len()).enumerate() {
        let digits: String = segment.chars().take_while(char::is_ascii_digit).collect();
        if digits.is_empty() {
            break;
        }
        parsed_any = true;
        numbers[index] = digits.parse::<u64>().unwrap_or(0);
    }

    parsed_any.then(|| Version {
        numbers,
        pre: pre.trim().to_string(),
    })
}

/// 比较两个版本号文本，左大于右返回 `Greater`。
///
/// 无法解析的一方视为最小版本（两者都无法解析视为相等），不会 panic。
pub fn compare_versions(left: &str, right: &str) -> Ordering {
    match (parse_version(left), parse_version(right)) {
        (Some(a), Some(b)) => compare_parsed(&a, &b),
        (Some(_), None) => Ordering::Greater,
        (None, Some(_)) => Ordering::Less,
        (None, None) => Ordering::Equal,
    }
}

fn compare_parsed(left: &Version, right: &Version) -> Ordering {
    match left.numbers.cmp(&right.numbers) {
        Ordering::Equal => {}
        other => return other,
    }
    match (left.pre.is_empty(), right.pre.is_empty()) {
        (true, true) => Ordering::Equal,
        // 正式版高于同号预发布版
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        (false, false) => compare_prerelease(&left.pre, &right.pre),
    }
}

/// 按点分段比较预发布标识：纯数字按数值比较且优先于字母标识。
fn compare_prerelease(left: &str, right: &str) -> Ordering {
    let mut left_parts = left.split('.');
    let mut right_parts = right.split('.');
    loop {
        match (left_parts.next(), right_parts.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(a), Some(b)) => {
                let ordering = match (a.parse::<u64>(), b.parse::<u64>()) {
                    (Ok(a), Ok(b)) => a.cmp(&b),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => a.cmp(b),
                };
                if ordering != Ordering::Equal {
                    return ordering;
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Release 查询
// ---------------------------------------------------------------------------

/// Release 附件。
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct ReleaseAsset {
    /// 文件名。
    #[serde(default)]
    pub name: String,
    /// 文件大小（字节，0 表示未知）。
    #[serde(default)]
    pub size: u64,
    /// 浏览器下载地址（GitHub 原始地址）。
    #[serde(default)]
    pub browser_download_url: String,
    /// 内容类型。
    #[serde(default)]
    pub content_type: String,
}

impl ReleaseAsset {
    /// 是否为 zip 压缩包（大小写不敏感）。
    pub fn is_zip(&self) -> bool {
        is_zip_file(Path::new(&self.name))
    }
}

/// Release 信息。
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ReleaseInfo {
    /// 标签名，例如 `v2.1.0`。
    #[serde(default)]
    pub tag_name: String,
    /// 发布标题。
    #[serde(default)]
    pub name: String,
    /// 更新说明（Markdown 原文，界面按纯文本展示）。
    #[serde(default)]
    pub body: String,
    /// 发布页地址。
    #[serde(default)]
    pub html_url: String,
    /// 发布时间（ISO 8601）。
    #[serde(default)]
    pub published_at: String,
    /// 附件列表。
    #[serde(default)]
    pub assets: Vec<ReleaseAsset>,
}

impl ReleaseInfo {
    /// 去掉 `v` 前缀后的版本号文本。
    pub fn version(&self) -> &str {
        let tag = self.tag_name.trim();
        tag.strip_prefix('v')
            .or_else(|| tag.strip_prefix('V'))
            .unwrap_or(tag)
            .trim()
    }

    /// 发布页地址（缺失时回退仓库发布页）。
    pub fn page_url(&self) -> &str {
        let url = self.html_url.trim();
        if url.is_empty() { RELEASES_URL } else { url }
    }

    /// 待展示的标题：优先发布标题，其次标签名。
    pub fn title(&self) -> &str {
        let name = self.name.trim();
        if name.is_empty() {
            self.tag_name.trim()
        } else {
            name
        }
    }
}

/// 从附件中挑选可下载项：优先 zip，排除 `Setup.exe`；没有 zip 时返回其余附件。
pub fn pick_release_assets(assets: &[ReleaseAsset]) -> Vec<ReleaseAsset> {
    let usable: Vec<ReleaseAsset> = assets
        .iter()
        .filter(|asset| !asset.browser_download_url.trim().is_empty() && !is_setup_exe(&asset.name))
        .cloned()
        .collect();

    let zips: Vec<ReleaseAsset> = usable.iter().filter(|a| a.is_zip()).cloned().collect();
    if zips.is_empty() { usable } else { zips }
}

/// 是否为安装程序（自动安装不支持，避免把安装包当 zip 解压）。
fn is_setup_exe(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with("setup.exe")
}

/// 解析 Release JSON 文本。
pub fn parse_release(text: &str) -> anyhow::Result<ReleaseInfo> {
    let info: ReleaseInfo =
        serde_json::from_str(text).map_err(|err| anyhow::anyhow!("更新信息解析失败：{err}"))?;
    if info.version().is_empty() {
        anyhow::bail!("更新信息缺少版本号（tag_name），请前往发布页手动下载");
    }
    Ok(info)
}

/// 请求最新 Release。
pub fn fetch_latest_release(http: &HttpClient) -> anyhow::Result<ReleaseInfo> {
    let mut response = http
        .agent()
        .get(API_LATEST_URL)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .call()
        .map_err(describe_request_error)?;
    let text = response
        .body_mut()
        .with_config()
        .limit(MAX_RELEASE_BYTES)
        .read_to_string()
        .map_err(|err| anyhow::anyhow!("读取更新信息失败：{err}"))?;
    parse_release(&text)
}

/// 查询最新版本并与当前版本比较：需要更新时返回 `Some`，已是最新返回 `None`。
pub fn check_latest(http: &HttpClient) -> anyhow::Result<Option<ReleaseInfo>> {
    let release = fetch_latest_release(http)?;
    if compare_versions(release.version(), VERSION) == Ordering::Greater {
        Ok(Some(release))
    } else {
        Ok(None)
    }
}

/// HTTPS 证书校验失败的提示（常见于代理/防火墙拦截或系统时间错误）。
const TLS_MESSAGE: &str =
    "安全连接（HTTPS）建立失败：证书校验未通过，可能被代理或防火墙拦截，请检查系统时间与网络设置";

/// HTTP 状态码 → 中文提示。
pub fn status_message(code: u16) -> String {
    match code {
        404 => {
            "未找到更新仓库或发布信息（HTTP 404），仓库可能尚未改名或尚未发布 Release".to_string()
        }
        403 => "GitHub API 访问受限（HTTP 403），可能触发了访问频率限制，请稍后重试".to_string(),
        429 => "GitHub API 请求过于频繁（HTTP 429），请稍后重试".to_string(),
        _ => format!("更新服务器返回 HTTP {code}，请稍后重试"),
    }
}

/// 把网络错误翻译成中文提示。
fn describe_request_error(err: ureq::Error) -> anyhow::Error {
    use ureq::Error as E;
    let text = match &err {
        E::StatusCode(code) => status_message(*code),
        E::Timeout(_) => "检查更新超时（15 秒），请检查网络后重试".to_string(),
        E::HostNotFound => "无法解析更新服务器地址，请检查网络连接".to_string(),
        E::Tls(_) => TLS_MESSAGE.to_string(),
        E::Io(io_err) if is_certificate_error(io_err) => TLS_MESSAGE.to_string(),
        E::ConnectionFailed | E::Io(_) => "无法连接更新服务器，请检查网络连接".to_string(),
        _ => format!("检查更新失败：{err}"),
    };
    anyhow::anyhow!(text)
}

/// rustls 的证书错误被包装成 `io::Error(InvalidData)`，这里按消息识别。
fn is_certificate_error(err: &std::io::Error) -> bool {
    let text = err.to_string();
    text.contains("Certificate")
        || text.contains("InvalidCertificate")
        || text.contains("UnknownIssuer")
        || text.contains("HandshakeFailure")
}

// ---------------------------------------------------------------------------
// 下载
// ---------------------------------------------------------------------------

/// 是否启用镜像下载；前缀为空时始终直连。
pub fn mirror_available(prefix: &str) -> bool {
    !prefix.trim().is_empty()
}

/// 计算实际下载地址：启用镜像时拼接前缀，否则使用原始地址。
pub fn download_url(asset_url: &str, use_mirror: bool, prefix: &str) -> String {
    if use_mirror && mirror_available(prefix) {
        mirror_url(prefix, asset_url)
    } else {
        asset_url.to_string()
    }
}

/// 系统“下载”文件夹，失败时回退 `%USERPROFILE%\Downloads`。
pub fn downloads_dir() -> PathBuf {
    if let Some(dir) = known_downloads_dir() {
        return dir;
    }
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        return PathBuf::from(profile).join("Downloads");
    }
    std::env::temp_dir()
}

/// 通过 `SHGetKnownFolderPath` 获取“下载”文件夹。
fn known_downloads_dir() -> Option<PathBuf> {
    // SAFETY: 传入的是系统内置 FOLDERID 常量指针；成功时返回由 COM 分配、
    // 必须用 CoTaskMemFree 释放的字符串，这里复制成 PathBuf 后立即释放。
    unsafe {
        let path = SHGetKnownFolderPath(&FOLDERID_Downloads, KNOWN_FOLDER_FLAG(0), None).ok()?;
        let text = path.to_string().ok();
        CoTaskMemFree(Some(path.0 as *const core::ffi::c_void));
        let text = text?;
        let text = text.trim();
        (!text.is_empty()).then(|| PathBuf::from(text))
    }
}

/// 清理文件名中的非法字符，并去掉结尾的空格与点。
pub fn sanitize_file_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.chars() {
        if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
            out.push('_');
        } else {
            out.push(ch);
        }
    }
    let trimmed = out.trim_end_matches([' ', '.']);
    if trimmed.is_empty() {
        "update.bin".to_string()
    } else {
        trimmed.to_string()
    }
}

/// 在目录内生成不冲突的文件名：重名时追加 ` (1)`、` (2)`。
pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let name = sanitize_file_name(name);
    let first = dir.join(&name);
    if !first.exists() {
        return first;
    }

    let (stem, ext) = match name.rfind('.') {
        Some(pos) if pos > 0 => (&name[..pos], &name[pos..]),
        _ => (name.as_str(), ""),
    };
    for index in 1..=999 {
        let candidate = dir.join(format!("{stem} ({index}){ext}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    first
}

/// 是否为 zip 文件（按扩展名判断，大小写不敏感）。
pub fn is_zip_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
}

/// 下载附件到 `dest`，完成后校验大小与 zip 完整性。
///
/// 取消或校验失败时删除已下载的文件（`HttpClient` 已负责删除 `.part` 残片）。
pub fn download_asset(
    http: &HttpClient,
    url: &str,
    dest: &Path,
    expected_size: u64,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64, Option<u64>),
) -> anyhow::Result<DownloadOutcome> {
    let outcome = http.download(url, dest, |done, total| {
        progress(done, total);
        !cancel.load(AtomicOrdering::Relaxed)
    })?;
    if outcome == DownloadOutcome::Canceled {
        return Ok(outcome);
    }

    if let Err(err) = verify_download(dest, expected_size) {
        remove_file_best_effort(dest);
        return Err(err);
    }
    Ok(outcome)
}

/// 校验下载结果：文件大小与附件一致（`expected_size > 0` 时），zip 需能完整解压。
pub fn verify_download(path: &Path, expected_size: u64) -> anyhow::Result<()> {
    let metadata = fs::metadata(path).map_err(|err| anyhow::anyhow!("读取下载文件失败：{err}"))?;
    let actual = metadata.len();
    if expected_size > 0 && actual != expected_size {
        anyhow::bail!(
            "下载文件大小不一致（期望 {expected_size} 字节，实际 {actual} 字节），请重新下载"
        );
    }
    if is_zip_file(path) {
        verify_zip(path)?;
    }
    Ok(())
}

/// 校验 zip 完整性：遍历条目读取到 sink（触发 CRC 校验），并限制条目数与解压总量。
pub fn verify_zip(path: &Path) -> anyhow::Result<()> {
    let file = File::open(path).map_err(|err| anyhow::anyhow!("打开压缩包失败：{err}"))?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|err| anyhow::anyhow!("压缩包损坏，请重新下载：{err}"))?;

    let count = archive.len();
    if count > ZIP_MAX_ENTRIES {
        anyhow::bail!("压缩包条目过多（{count} 个，上限 {ZIP_MAX_ENTRIES}），已拒绝解压");
    }

    let mut total: u64 = 0;
    for index in 0..count {
        let mut entry = archive
            .by_index(index)
            .map_err(|err| anyhow::anyhow!("读取压缩包条目失败：{err}"))?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().to_string();
        let size = entry.size();
        if size > ZIP_MAX_ENTRY_BYTES {
            anyhow::bail!(
                "压缩包内文件 {name} 过大（{size} 字节，上限 {ZIP_MAX_ENTRY_BYTES}），已拒绝解压"
            );
        }
        total = total.saturating_add(size);
        if total > ZIP_MAX_TOTAL_BYTES {
            anyhow::bail!("压缩包解压总量超过上限（{ZIP_MAX_TOTAL_BYTES} 字节），已拒绝解压");
        }
        std::io::copy(&mut entry, &mut std::io::sink())
            .map_err(|err| anyhow::anyhow!("压缩包内文件 {name} 校验失败：{err}"))?;
    }
    Ok(())
}

/// 尽力删除文件（被杀软/索引占用时重试几次）。
pub fn remove_file_best_effort(path: &Path) {
    for attempt in 0..3 {
        match fs::remove_file(path) {
            Ok(()) => return,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
            Err(err) => {
                if attempt == 2 {
                    log::warn!("删除文件 {} 失败：{err}", path.display());
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(80));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 安装
// ---------------------------------------------------------------------------

/// 纯 ASCII 的安装辅助脚本：等待主进程退出 → 解压到 staging → 备份 `.old` →
/// 覆盖安装目录（跳过 `config.json` / `data` / `temp` / `log`）→ 重新启动。
pub const INSTALL_SCRIPT: &str = r#"param(
  [int]$WaitPid,
  [string]$Zip,
  [string]$Dest,
  [string]$Exe,
  [string]$Log
)
$ErrorActionPreference = 'Continue'
function WriteLog([string]$m) {
  try { Add-Content -LiteralPath $Log -Value ("[" + (Get-Date -Format 'yyyy-MM-dd HH:mm:ss') + "] " + $m) -Encoding UTF8 } catch {}
}
function MoveToOld([string]$path) {
  if (-not (Test-Path -LiteralPath $path)) { return }
  $bak = $path + '.old'
  if (Test-Path -LiteralPath $bak) { Remove-Item -LiteralPath $bak -Force -ErrorAction SilentlyContinue }
  Move-Item -LiteralPath $path -Destination $bak -Force -ErrorAction SilentlyContinue
}
$skip = @('config.json', 'data', 'temp', 'log')
$work = Join-Path $env:TEMP 'update\staging'
WriteLog ('start: zip=' + $Zip + ' dest=' + $Dest + ' exe=' + $Exe)
try {
  if ($WaitPid -gt 0) {
    try { Wait-Process -Id $WaitPid -Timeout 30 -ErrorAction Stop } catch { WriteLog ('wait pid skipped: ' + $_.Exception.Message) }
  }
  Start-Sleep -Milliseconds 600
  if (Test-Path -LiteralPath $work) { Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue }
  New-Item -ItemType Directory -Path $work -Force | Out-Null
  Expand-Archive -LiteralPath $Zip -DestinationPath $work -Force
  WriteLog ('extracted: ' + $work)
  foreach ($item in Get-ChildItem -LiteralPath $work) {
    if ($skip -contains $item.Name.ToLowerInvariant()) { WriteLog ('skip: ' + $item.Name); continue }
    $target = Join-Path $Dest $item.Name
    if ($item.PSIsContainer) {
      $files = Get-ChildItem -LiteralPath $item.FullName -Recurse -File
      foreach ($f in $files) {
        $rel = $f.FullName.Substring($item.FullName.Length).TrimStart('\')
        $destFile = Join-Path $target $rel
        $destDir = Split-Path -Parent $destFile
        if (-not (Test-Path -LiteralPath $destDir)) { New-Item -ItemType Directory -Path $destDir -Force | Out-Null }
        MoveToOld $destFile
        Copy-Item -LiteralPath $f.FullName -Destination $destFile -Force
      }
    } else {
      MoveToOld $target
      Copy-Item -LiteralPath $item.FullName -Destination $target -Force
    }
  }
  WriteLog 'files copied'
  Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
  Start-Process -FilePath $Exe -WorkingDirectory $Dest
  WriteLog ('restarted: ' + $Exe)
} catch {
  WriteLog ('failed: ' + $_.Exception.Message)
  try {
    $backups = Get-ChildItem -LiteralPath $Dest -Recurse -Filter *.old -File -ErrorAction SilentlyContinue
    foreach ($b in $backups) {
      $orig = $b.FullName.Substring(0, $b.FullName.Length - 4)
      Copy-Item -LiteralPath $b.FullName -Destination $orig -Force -ErrorAction SilentlyContinue
    }
    WriteLog 'restored backups'
  } catch {}
  try { Start-Process -FilePath $Exe -WorkingDirectory $Dest; WriteLog 'restarted after failure' } catch { WriteLog 'restart failed' }
}
"#;

/// 更新临时目录：`%TEMP%\update`。
pub fn install_dir() -> PathBuf {
    std::env::temp_dir().join("update")
}

/// 辅助脚本日志：`%TEMP%\classtools_update.log`。
pub fn install_log_path() -> PathBuf {
    std::env::temp_dir().join(INSTALL_LOG_NAME)
}

/// 安装计划：辅助脚本、压缩包、安装目录、目标 exe 与日志路径。
#[derive(Clone, Debug)]
pub struct InstallPlan {
    /// 辅助脚本路径。
    pub script: PathBuf,
    /// 已下载的 zip。
    pub zip: PathBuf,
    /// 安装目录（exe 所在目录）。
    pub dest: PathBuf,
    /// 目标 exe 全路径。
    pub exe: PathBuf,
    /// 辅助脚本日志。
    pub log: PathBuf,
}

/// 目录是否可写：写入探测文件后立即删除。
pub fn is_dir_writable(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    let probe = dir.join(".classtools_update_probe");
    match fs::write(&probe, b"probe") {
        Ok(()) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// 把辅助脚本写入 `dir\install.ps1`。
pub fn write_install_script(dir: &Path) -> anyhow::Result<PathBuf> {
    fs::create_dir_all(dir).map_err(|err| anyhow::anyhow!("创建更新临时目录失败：{err}"))?;
    let script = dir.join(INSTALL_SCRIPT_NAME);
    fs::write(&script, INSTALL_SCRIPT.as_bytes())
        .map_err(|err| anyhow::anyhow!("写入更新脚本失败：{err}"))?;
    Ok(script)
}

/// 生成安装计划并写出辅助脚本（安装前会检查安装目录可写）。
pub fn prepare_install(zip: &Path) -> anyhow::Result<InstallPlan> {
    if !zip.is_file() {
        anyhow::bail!("安装包不存在，请重新下载");
    }
    if !is_zip_file(zip) {
        anyhow::bail!("该附件不是 zip 压缩包，无法自动安装，请手动处理");
    }

    let exe = std::env::current_exe().map_err(|err| anyhow::anyhow!("无法确定程序路径：{err}"))?;
    let dest = exe
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| anyhow::anyhow!("无法确定安装目录"))?;
    if !is_dir_writable(&dest) {
        anyhow::bail!("安装目录不可写，请用管理员身份运行或手动解压覆盖");
    }

    let script = write_install_script(&install_dir())?;
    Ok(InstallPlan {
        script,
        zip: zip.to_path_buf(),
        dest,
        exe,
        log: install_log_path(),
    })
}

/// 以隐藏窗口、脱离方式启动辅助脚本（不等待其结束）。
pub fn spawn_install(plan: &InstallPlan) -> anyhow::Result<()> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    let mut command = Command::new("powershell.exe");
    command
        .arg("-NoProfile")
        .arg("-ExecutionPolicy")
        .arg("Bypass")
        .arg("-WindowStyle")
        .arg("Hidden")
        .arg("-File")
        .arg(&plan.script)
        .arg("-WaitPid")
        .arg(std::process::id().to_string())
        .arg("-Zip")
        .arg(&plan.zip)
        .arg("-Dest")
        .arg(&plan.dest)
        .arg("-Exe")
        .arg(&plan.exe)
        .arg("-Log")
        .arg(&plan.log)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0 | DETACHED_PROCESS.0);

    command
        .spawn()
        .map_err(|err| anyhow::anyhow!("无法启动安装脚本：{err}"))?;
    log::info!(
        "安装脚本已启动（pid {}），等待主进程退出后替换 {}",
        std::process::id(),
        plan.dest.display()
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// 旧文件清理
// ---------------------------------------------------------------------------

/// 递归删除目录下的 `*.old` 备份，返回删除数量。
///
/// 失败只记录日志，不影响启动；目录不存在时直接返回。
pub fn cleanup_old_files(dir: &Path) -> usize {
    let mut removed = 0usize;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => {
                    stack.push(path);
                    continue;
                }
                Ok(_) => {}
                Err(_) => continue,
            }
            if path.extension().and_then(|ext| ext.to_str()) != Some("old") {
                continue;
            }
            match fs::remove_file(&path) {
                Ok(()) => removed += 1,
                Err(err) => log::warn!("清理旧版本备份 {} 失败：{err}", path.display()),
            }
        }
    }
    if removed > 0 {
        log::info!("已清理 {removed} 个旧版本备份文件（*.old）");
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// 准备独立测试目录。
    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("classtools-update-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("创建测试目录");
        dir
    }

    fn asset(name: &str, size: u64) -> ReleaseAsset {
        ReleaseAsset {
            name: name.to_string(),
            size,
            browser_download_url: format!("https://example.com/{name}"),
            content_type: String::new(),
        }
    }

    #[test]
    fn repository_constants_match_derived_urls() {
        assert_eq!(REPO_OWNER, "BUXIN-A");
        assert_eq!(REPO_NAME, "ClassTools");
        assert_eq!(
            API_LATEST_URL,
            format!("https://api.github.com/repos/{REPO_OWNER}/{REPO_NAME}/releases/latest")
        );
        assert_eq!(
            RELEASES_URL,
            format!("https://github.com/{REPO_OWNER}/{REPO_NAME}/releases")
        );
        assert_eq!(
            REPOSITORY_URL,
            format!("https://github.com/{REPO_OWNER}/{REPO_NAME}")
        );
        // 当前版本取自 Cargo.toml
        assert_eq!(VERSION, env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn parse_version_accepts_common_forms() {
        assert_eq!(parse_version("3.0.0").unwrap().numbers, [3, 0, 0]);
        assert_eq!(parse_version("v3.1").unwrap().numbers, [3, 1, 0]);
        assert_eq!(parse_version("V3").unwrap().numbers, [3, 0, 0]);
        assert_eq!(parse_version("  v3.0.0  ").unwrap().numbers, [3, 0, 0]);

        let pre = parse_version("v3.0.0-rc.2").expect("预发布版本");
        assert_eq!(pre.numbers, [3, 0, 0]);
        assert_eq!(pre.pre, "rc.2");
        assert!(pre.is_prerelease());

        // 构建元数据被忽略
        assert_eq!(parse_version("3.0.0+build.5").unwrap().pre, "");
        assert_eq!(parse_version("3.0.0-rc.1+build.5").unwrap().pre, "rc.1");

        // 非法文本不 panic
        assert!(parse_version("").is_none());
        assert!(parse_version("v").is_none());
        assert!(parse_version("latest").is_none());
    }

    #[test]
    fn compare_versions_follows_semver() {
        assert_eq!(compare_versions("v3.0.0", "2.9.9"), Ordering::Greater);
        assert_eq!(compare_versions("3.0.0", "v3.0.0"), Ordering::Equal);
        assert_eq!(compare_versions("3.0", "3.0.0"), Ordering::Equal);
        assert_eq!(compare_versions("3.0.10", "3.0.9"), Ordering::Greater);
        assert_eq!(compare_versions("1.0.0", "1.0.1"), Ordering::Less);
        // 预发布低于同号正式版
        assert_eq!(compare_versions("3.0.0-beta", "3.0.0"), Ordering::Less);
        assert_eq!(compare_versions("3.0.0", "3.0.0-rc.1"), Ordering::Greater);
        assert_eq!(compare_versions("3.0.0-rc.1", "3.0.0-rc.2"), Ordering::Less);
        assert_eq!(
            compare_versions("3.0.0-alpha", "3.0.0-beta"),
            Ordering::Less
        );
        // 无法解析的一方视为最小
        assert_eq!(compare_versions("latest", "3.0.0"), Ordering::Less);
        assert_eq!(compare_versions("3.0.0", "broken"), Ordering::Greater);
        assert_eq!(compare_versions("broken", "?"), Ordering::Equal);
    }

    #[test]
    fn parse_release_reads_github_payload() {
        let text = r####"{
          "tag_name": "v2.1.0",
          "name": "ClassTools 2.1.0",
          "body": "### 新增\n- 更新窗口",
          "html_url": "https://github.com/BUXIN-A/ClassTools/releases/tag/v2.1.0",
          "published_at": "2026-12-01T08:00:00Z",
          "assets": [
            {
              "name": "ClassTools-v2.1.0-win64.zip",
              "size": 123,
              "browser_download_url": "https://example.com/ClassTools-v2.1.0-win64.zip",
              "content_type": "application/zip"
            }
          ]
        }"####;
        let info = parse_release(text).expect("解析 Release");
        assert_eq!(info.version(), "2.1.0");
        assert_eq!(info.title(), "ClassTools 2.1.0");
        assert_eq!(info.published_at, "2026-12-01T08:00:00Z");
        assert_eq!(info.assets.len(), 1);
        assert_eq!(info.assets[0].size, 123);
        assert!(info.assets[0].is_zip());
        assert_eq!(info.page_url(), info.html_url);

        // 缺失字段时容错
        let info = parse_release(r#"{ "tag_name": "v3.0.0" }"#).expect("最小字段");
        assert!(info.assets.is_empty());
        assert_eq!(info.page_url(), RELEASES_URL);
        assert_eq!(info.title(), "v3.0.0");

        // JSON 非法与缺少版本号
        assert!(parse_release("{ not json").is_err());
        let err = parse_release(r#"{ "tag_name": "  " }"#).unwrap_err();
        assert!(err.to_string().contains("缺少版本号"), "{err}");
    }

    #[test]
    fn pick_release_assets_prefers_zip() {
        let assets = vec![
            asset("ClassTools-v2.1.0-win64-Setup.exe", 10),
            asset("README.md", 1),
            asset("ClassTools-v2.1.0-win64.ZIP", 20),
        ];
        let picked = pick_release_assets(&assets);
        assert_eq!(picked.len(), 1, "{picked:?}");
        assert_eq!(picked[0].name, "ClassTools-v2.1.0-win64.ZIP");

        // 没有 zip 时返回其余附件（仍排除 Setup.exe 与空地址）
        let assets = vec![
            asset("ClassTools-v2.1.0-win64-Setup.exe", 10),
            asset("notes.txt", 2),
            ReleaseAsset {
                name: "empty.bin".to_string(),
                size: 0,
                browser_download_url: String::new(),
                content_type: String::new(),
            },
        ];
        let picked = pick_release_assets(&assets);
        assert_eq!(picked.len(), 1);
        assert_eq!(picked[0].name, "notes.txt");

        // 空资产
        assert!(pick_release_assets(&[]).is_empty());
    }

    #[test]
    fn sanitize_file_name_replaces_invalid_chars() {
        assert_eq!(sanitize_file_name("a/b:c.zip"), "a_b_c.zip");
        assert_eq!(sanitize_file_name("名前<2>.zip"), "名前_2_.zip");
        assert_eq!(sanitize_file_name("trailing."), "trailing");
        assert_eq!(sanitize_file_name("   "), "update.bin");
        assert_eq!(sanitize_file_name("ok-name_v2.zip"), "ok-name_v2.zip");
    }

    #[test]
    fn unique_path_appends_index() {
        let dir = temp_dir("unique");
        let first = unique_path(&dir, "update.zip");
        assert_eq!(first, dir.join("update.zip"));
        fs::write(&first, b"x").expect("写入文件");
        let second = unique_path(&dir, "update.zip");
        assert_eq!(second, dir.join("update (1).zip"));
        fs::write(&second, b"x").expect("写入文件");
        assert_eq!(unique_path(&dir, "update.zip"), dir.join("update (2).zip"));
        // 非法字符同样被清理
        assert_eq!(unique_path(&dir, "a:b.zip"), dir.join("a_b.zip"));
    }

    #[test]
    fn status_messages_are_localized() {
        let not_found = status_message(404);
        assert!(not_found.contains("404"), "{not_found}");
        assert!(not_found.contains("尚未改名"), "{not_found}");

        let forbidden = status_message(403);
        assert!(forbidden.contains("频率"), "{forbidden}");

        let limited = status_message(429);
        assert!(limited.contains("429"), "{limited}");

        let other = status_message(500);
        assert!(other.contains("HTTP 500"), "{other}");
    }

    #[test]
    fn certificate_errors_are_detected() {
        let cert = std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "invalid peer certificate: InvalidCertificate(UnknownIssuer)",
        );
        assert!(is_certificate_error(&cert));
        let plain = std::io::Error::new(std::io::ErrorKind::ConnectionRefused, "refused");
        assert!(!is_certificate_error(&plain));
    }

    #[test]
    fn download_url_uses_mirror_only_when_enabled() {
        let url = "https://github.com/BUXIN-A/ClassTools/releases/download/v2/a.zip";
        assert_eq!(
            download_url(url, true, "https://gh-proxy.com/"),
            format!("https://gh-proxy.com/{url}")
        );
        assert_eq!(download_url(url, false, "https://gh-proxy.com/"), url);
        assert_eq!(download_url(url, true, "  "), url);
        assert!(!mirror_available(" "));
        assert!(mirror_available("https://gh-proxy.com/"));
    }

    #[test]
    fn verify_download_checks_size_and_zip() {
        let dir = temp_dir("verify");
        let path = dir.join("update.zip");
        let data = b"0123456789abcdef".repeat(32);
        write_zip(&path, &[("ClassTools.exe", data.as_slice())]);

        let size = fs::metadata(&path).expect("读取元数据").len();
        verify_download(&path, size).expect("zip 校验通过");
        // size 为 0 表示未知，跳过大小校验
        verify_download(&path, 0).expect("未提供大小时跳过校验");

        let err = verify_download(&path, size + 1).unwrap_err();
        assert!(err.to_string().contains("大小不一致"), "{err}");

        // 数据被篡改（CRC 不一致）
        corrupt_byte(&path, b"0123456789abcdef");
        let err = verify_download(&path, size).unwrap_err();
        assert!(err.to_string().contains("校验失败"), "{err}");

        // 非 zip 内容
        let broken = dir.join("broken.zip");
        fs::write(&broken, b"not a zip").expect("写入损坏文件");
        let err = verify_download(&broken, 0).unwrap_err();
        assert!(err.to_string().contains("压缩包损坏"), "{err}");
    }

    #[test]
    fn remove_file_best_effort_deletes_leftovers() {
        let dir = temp_dir("remove");
        let path = dir.join("a.zip.part");
        fs::write(&path, b"x").expect("写入文件");
        remove_file_best_effort(&path);
        assert!(!path.exists());
        // 文件不存在时静默返回
        remove_file_best_effort(&path);
    }

    #[test]
    fn install_script_is_ascii_and_contains_parameters() {
        assert!(INSTALL_SCRIPT.is_ascii(), "脚本必须为纯 ASCII");
        for needle in [
            "$WaitPid",
            "$Zip",
            "$Dest",
            "$Exe",
            "$Log",
            "Wait-Process",
            "Expand-Archive",
            "staging",
            "'config.json'",
            "'data'",
            "'temp'",
            "'log'",
            "MoveToOld",
            "Start-Process",
        ] {
            assert!(
                INSTALL_SCRIPT.contains(needle),
                "脚本缺少关键片段：{needle}"
            );
        }
        // 只有参数区声明，正文通过命令行传入
        assert!(INSTALL_SCRIPT.contains("param("));
    }

    #[test]
    fn write_install_script_creates_ascii_file() {
        let dir = temp_dir("script").join("update");
        let script = write_install_script(&dir).expect("写入脚本");
        assert!(script.is_file());
        assert_eq!(
            script.file_name().and_then(|n| n.to_str()),
            Some("install.ps1")
        );
        let text = fs::read_to_string(&script).expect("读取脚本");
        assert!(text.is_ascii());
        assert!(text.contains("$Dest"));
        assert!(text.contains("'config.json'"));
    }

    #[test]
    fn install_dir_and_log_follow_temp_layout() {
        let base = std::env::temp_dir();
        assert_eq!(install_dir(), base.join("update"));
        assert_eq!(install_log_path(), base.join("classtools_update.log"));
    }

    #[test]
    fn cleanup_old_files_removes_backups_only() {
        let dir = temp_dir("cleanup");
        let nested = dir.join("sub");
        fs::create_dir_all(&nested).expect("创建子目录");
        fs::write(dir.join("ClassTools.exe.old"), b"x").expect("写入备份");
        fs::write(nested.join("data.json.old"), b"x").expect("写入备份");
        fs::write(dir.join("ClassTools.exe"), b"x").expect("写入正式文件");
        fs::write(nested.join("data.json"), b"x").expect("写入正式文件");

        assert_eq!(cleanup_old_files(&dir), 2);
        assert!(!dir.join("ClassTools.exe.old").exists());
        assert!(!nested.join("data.json.old").exists());
        assert!(dir.join("ClassTools.exe").is_file());
        assert!(nested.join("data.json").is_file());

        // 再次清理无事可做；目录不存在也不报错
        assert_eq!(cleanup_old_files(&dir), 0);
        assert_eq!(cleanup_old_files(&dir.join("missing")), 0);
    }

    /// 用 zip crate 生成测试压缩包（Stored，便于后续篡改字节）。
    fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let file = File::create(path).expect("创建测试 zip");
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, data) in entries {
            writer.start_file(*name, options).expect("写入条目");
            writer.write_all(data).expect("写入数据");
        }
        writer.finish().expect("完成 zip");
    }

    /// 把文件内容中首次出现的 `needle` 首字节篡改，制造 CRC 不一致。
    fn corrupt_byte(path: &Path, needle: &[u8]) {
        let mut bytes = fs::read(path).expect("读取文件");
        let position = bytes
            .windows(needle.len())
            .position(|window| window == needle)
            .expect("找到数据段");
        bytes[position] ^= 0xFF;
        fs::write(path, bytes).expect("写回文件");
    }
}
