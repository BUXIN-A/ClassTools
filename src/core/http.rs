//! 轻量网络客户端（ureq + rustls）。
//!
//! - 统一 UA：`ClassTools/<版本>`
//! - 连接超时 5 秒、总超时 15 秒、响应体上限 8MB
//! - 下载先写 `<目标>.part`，完成后改名；取消或失败时删除残片（带重试）

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::de::DeserializeOwned;
use ureq::Agent;

/// 单次响应体上限：8MB。
pub const MAX_BODY_BYTES: u64 = 8 * 1024 * 1024;
/// 连接超时。
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// 单次请求总超时。
const TOTAL_TIMEOUT: Duration = Duration::from_secs(15);
/// 下载读缓冲区大小。
const CHUNK_SIZE: usize = 64 * 1024;

/// 下载结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadOutcome {
    /// 已完整下载并改名为目标文件。
    Completed,
    /// 用户通过回调取消。
    Canceled,
}

/// HTTP 客户端。
#[derive(Clone, Debug)]
pub struct HttpClient {
    agent: Agent,
}

impl HttpClient {
    /// 创建客户端，`version` 用于拼装 User-Agent。
    pub fn new(version: &str) -> Self {
        let config = Agent::config_builder()
            .user_agent(format!("ClassTools/{version}"))
            .timeout_connect(Some(CONNECT_TIMEOUT))
            .timeout_global(Some(TOTAL_TIMEOUT))
            .build();
        Self {
            agent: Agent::new_with_config(config),
        }
    }

    /// 底层 agent，供后续需要自定义请求的场景使用。
    pub fn agent(&self) -> &Agent {
        &self.agent
    }

    /// GET 文本。
    pub fn get_text(&self, url: &str) -> anyhow::Result<String> {
        let mut response = self
            .agent
            .get(url)
            .call()
            .map_err(|err| anyhow::anyhow!("请求 {url} 失败：{err}"))?;
        response
            .body_mut()
            .with_config()
            .limit(MAX_BODY_BYTES)
            .read_to_string()
            .map_err(|err| anyhow::anyhow!("读取 {url} 响应失败：{err}"))
    }

    /// GET 并解析 JSON。
    pub fn get_json<T: DeserializeOwned>(&self, url: &str) -> anyhow::Result<T> {
        let text = self.get_text(url)?;
        serde_json::from_str(&text).map_err(|err| anyhow::anyhow!("解析 {url} 响应失败：{err}"))
    }

    /// GET 二进制，`max` 为允许的最大字节数。
    pub fn get_bytes(&self, url: &str, max: u64) -> anyhow::Result<Vec<u8>> {
        let mut response = self
            .agent
            .get(url)
            .call()
            .map_err(|err| anyhow::anyhow!("请求 {url} 失败：{err}"))?;
        response
            .body_mut()
            .with_config()
            .limit(max)
            .read_to_vec()
            .map_err(|err| anyhow::anyhow!("读取 {url} 响应失败：{err}"))
    }

    /// 下载到 `dest`：先写 `<dest>.part`，完成后改名。
    ///
    /// `progress(已下载字节, 总字节)` 返回 `false` 表示取消。
    pub fn download(
        &self,
        url: &str,
        dest: &Path,
        mut progress: impl FnMut(u64, Option<u64>) -> bool,
    ) -> anyhow::Result<DownloadOutcome> {
        let mut response = self
            .agent
            .get(url)
            .call()
            .map_err(|err| anyhow::anyhow!("下载 {url} 失败：{err}"))?;
        let total = response.body().content_length();

        let part = part_path(dest);
        if let Some(parent) = part.parent() {
            fs::create_dir_all(parent).map_err(|err| anyhow::anyhow!("创建下载目录失败：{err}"))?;
        }

        let result = (|| -> anyhow::Result<DownloadOutcome> {
            let mut file = File::create(&part)
                .map_err(|err| anyhow::anyhow!("创建临时文件 {} 失败：{err}", part.display()))?;
            let mut reader = response.body_mut().with_config().limit(u64::MAX).reader();
            let mut buffer = vec![0u8; CHUNK_SIZE];
            let mut received: u64 = 0;
            loop {
                let read = reader
                    .read(&mut buffer)
                    .map_err(|err| anyhow::anyhow!("下载数据读取失败：{err}"))?;
                if read == 0 {
                    break;
                }
                file.write_all(&buffer[..read])
                    .map_err(|err| anyhow::anyhow!("写入临时文件失败：{err}"))?;
                received += read as u64;
                if !progress(received, total) {
                    return Ok(DownloadOutcome::Canceled);
                }
            }
            file.flush()
                .map_err(|err| anyhow::anyhow!("刷新临时文件失败：{err}"))?;
            drop(file);

            replace_file(&part, dest)?;
            Ok(DownloadOutcome::Completed)
        })();

        if !matches!(result, Ok(DownloadOutcome::Completed)) {
            remove_with_retry(&part);
        }
        result
    }
}

/// 拼接镜像地址。
///
/// 前缀为空时原样返回；前缀缺少结尾 `/` 时自动补上；
/// 原地址已带此前缀时不重复拼接。
pub fn mirror_url(prefix: &str, original: &str) -> String {
    let prefix = prefix.trim();
    if prefix.is_empty() {
        return original.to_string();
    }
    let mut base = prefix.to_string();
    if !base.ends_with('/') {
        base.push('/');
    }
    if original.starts_with(&base) {
        return original.to_string();
    }
    format!("{base}{original}")
}

/// 下载临时文件路径：`<目标>.part`。
pub fn part_path(dest: &Path) -> PathBuf {
    let mut name = dest.as_os_str().to_os_string();
    name.push(".part");
    PathBuf::from(name)
}

/// 用临时文件替换目标文件（目标被占用时先删除再重试）。
fn replace_file(part: &Path, dest: &Path) -> anyhow::Result<()> {
    match fs::rename(part, dest) {
        Ok(()) => Ok(()),
        Err(first) => {
            let _ = fs::remove_file(dest);
            fs::rename(part, dest).map_err(|second| {
                anyhow::anyhow!(
                    "重命名 {} 失败：{second}（首次错误：{first}）",
                    dest.display()
                )
            })
        }
    }
}

/// 删除未完成文件，失败时重试 3 次。
fn remove_with_retry(path: &Path) {
    for attempt in 0..3 {
        match fs::remove_file(path) {
            Ok(()) => return,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
            Err(err) => {
                if attempt == 2 {
                    log::warn!("删除未完成文件 {} 失败：{err}", path.display());
                } else {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirror_url_prepends_prefix() {
        assert_eq!(
            mirror_url(
                "https://gh-proxy.com/",
                "https://github.com/BUXIN-A/ClassTools/releases/download/v2/a.zip"
            ),
            "https://gh-proxy.com/https://github.com/BUXIN-A/ClassTools/releases/download/v2/a.zip"
        );
    }

    #[test]
    fn mirror_url_normalizes_prefix_and_avoids_duplicates() {
        // 缺少结尾斜杠时自动补齐
        assert_eq!(
            mirror_url("https://gh-proxy.com", "https://github.com/a/b"),
            "https://gh-proxy.com/https://github.com/a/b"
        );
        // 已有前缀时不重复拼接
        let once = mirror_url("https://gh-proxy.com/", "https://github.com/a/b");
        assert_eq!(mirror_url("https://gh-proxy.com/", &once), once);
        // 空前缀原样返回
        assert_eq!(
            mirror_url("  ", "https://github.com/a/b"),
            "https://github.com/a/b"
        );
    }

    #[test]
    fn part_path_appends_suffix() {
        let part = part_path(Path::new("C:\\temp\\a.zip"));
        assert_eq!(part, PathBuf::from("C:\\temp\\a.zip.part"));
    }
}
