//! DeepSeek Harness (DSH) Desktop 的官方 feed / 安装 / 更新 / 卸载命令。
//!
//! 只支持 DeepSeek 官方发布源提供的 Windows x64 与 macOS 包；Linux 官方 feed
//! 全部返回 404，因此显式视为不支持。安装与更新统一走本模块的专用命令，
//! 不落入通用 CLI 生命周期命令。

use crate::error::AppError;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use futures::StreamExt;
use serde::Serialize;
use sha2::{Digest, Sha512};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::mpsc;
use std::time::Duration;

#[cfg(target_os = "macos")]
use std::fs;

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x08000000;

/// 未安装或读不到 resources/app-update.yml 时的默认渠道。
const DEFAULT_CHANNEL: &str = "stable";

/// Windows NSIS 卸载信息所在注册表根。
#[cfg(target_os = "windows")]
const UNINSTALL_ROOT: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall";

#[cfg(target_os = "macos")]
const MAC_APP_PATH: &str = "/Applications/DSH Desktop.app";

/// 官方 feed 中一个候选安装包的解析结果。
#[derive(Debug, Clone)]
pub struct DshFeed {
    pub version: String,
    pub url: String,
    pub size: Option<u64>,
    pub sha512: Option<String>,
}

/// DSH Desktop 的安装状态。latest_error 用来携带 feed / 本地版本探测的非致命错误。
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DshDesktopStatus {
    installed: bool,
    version: Option<String>,
    install_path: Option<String>,
    channel: String,
    feed_version: Option<String>,
    update_available: bool,
    supported: bool,
    latest_error: Option<String>,
}

/// 本机安装信息。
#[derive(Debug)]
struct InstalledInfo {
    installed: bool,
    version: Option<String>,
    install_path: Option<PathBuf>,
    probe_error: Option<String>,
}

/// Windows 注册表里的 DSH 卸载信息。
#[cfg(target_os = "windows")]
#[derive(Debug)]
struct WindowsInstallInfo {
    version: Option<String>,
    install_path: Option<PathBuf>,
    uninstall_string: Option<String>,
}

/// 流式下载过程中传给阻塞写线程的消息。
#[derive(Debug)]
enum DownloadMessage {
    Chunk(Vec<u8>),
    Error(String),
}

/// 下载完成后的字节数与 SHA-512 摘要。
#[derive(Debug)]
struct DownloadDigest {
    size: u64,
    sha512: [u8; 64],
}

/// 按当前平台 / 架构与渠道映射官方 feed 地址；不支持时返回 None。
fn platform_feed(channel: &str) -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH, channel) {
        ("windows", "x86_64", "stable") => {
            Some("https://download.deepseek.com/dsh-desk/feeds/win-x64/stable.yml")
        }
        ("windows", "x86_64", "nightly") => {
            Some("https://download.deepseek.com/dsh-desk/feeds/win-x64/nightly.yml")
        }
        ("macos", "aarch64", "stable") => {
            Some("https://download.deepseek.com/dsh-desk/feeds/stable-mac.yml")
        }
        ("macos", "aarch64", "nightly") => {
            Some("https://download.deepseek.com/dsh-desk/feeds/nightly-mac.yml")
        }
        ("macos", "x86_64", "nightly") => {
            Some("https://download.deepseek.com/dsh-desk/feeds/nightly-mac.yml")
        }
        _ => None,
    }
}

/// 官方安装包目录。feed 的 url 若是相对路径，以此为解析基址。
fn download_base(channel: &str) -> Option<String> {
    let platform = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => "win-x64",
        ("macos", "aarch64") => "mac-arm64",
        ("macos", "x86_64") => "mac-x64",
        _ => return None,
    };

    match channel {
        "stable" | "nightly" => Some(format!(
            "https://download.deepseek.com/dsh-desk/bin/{platform}/{channel}/"
        )),
        _ => None,
    }
}

/// 拉取并解析官方 feed。相对安装包地址会被解析成可直接下载的绝对 URL。
pub(crate) async fn fetch_feed(channel: &str) -> Result<DshFeed, AppError> {
    let feed_url = platform_feed(channel).ok_or_else(unsupported_platform)?;
    let client = crate::proxy::http_client::get();
    let response = client
        .get(feed_url)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|error| {
            AppError::Message(format!("请求 DSH 官方 feed 失败 ({feed_url}): {error}"))
        })?;

    let status = response.status();
    if !status.is_success() {
        return Err(AppError::Message(format!(
            "DSH 官方 feed 请求失败 ({feed_url}): HTTP {status}"
        )));
    }

    let text = response.text().await.map_err(|error| {
        AppError::Message(format!("读取 DSH 官方 feed 失败 ({feed_url}): {error}"))
    })?;
    let document: serde_yaml::Value = serde_yaml::from_str(&text)
        .map_err(|error| AppError::Config(format!("解析 DSH 官方 feed 失败: {error}")))?;
    let mapping = document.as_mapping().ok_or_else(|| {
        AppError::Config("解析 DSH 官方 feed 失败: 顶层不是 YAML mapping".to_string())
    })?;

    let version = yaml_string(mapping, &["version"])
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| AppError::Config("解析 DSH 官方 feed 失败: 缺少顶层 version".to_string()))?
        .to_string();

    let files = yaml_sequence(mapping, &["files"])
        .and_then(|files| files.first())
        .ok_or_else(|| AppError::Config("解析 DSH 官方 feed 失败: files[0] 缺失".to_string()))?;
    let file_mapping = files.as_mapping().ok_or_else(|| {
        AppError::Config("解析 DSH 官方 feed 失败: files[0] 不是 mapping".to_string())
    })?;

    let raw_url = yaml_string(file_mapping, &["url", "path"])
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            AppError::Config("解析 DSH 官方 feed 失败: files[0] 缺少 url".to_string())
        })?;
    let url = resolve_download_url(channel, raw_url)?;

    let sha512 = yaml_string(file_mapping, &["sha512"])
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let size = yaml_u64(file_mapping, &["size"]);

    Ok(DshFeed {
        version,
        url,
        size,
        sha512,
    })
}

/// 按本机安装目录 resources/app-update.yml 的 channel 取最新版本。
#[allow(dead_code)] // 留给后续 UI / 测试用，别按未使用删掉。
pub(crate) async fn fetch_latest_version_for_channel() -> Result<String, AppError> {
    let channel = installed_channel();
    fetch_feed(&channel).await.map(|feed| feed.version)
}

/// 获取 DSH Desktop 安装 / 更新状态。feed 拉取失败不会让命令失败。
#[tauri::command]
pub async fn get_dsh_desktop_status() -> Result<DshDesktopStatus, AppError> {
    let info = current_installed_info();
    let channel = installed_channel();
    let supported = platform_feed(&channel).is_some();
    let mut feed_version = None;
    let mut latest_error = info.probe_error.clone();

    if supported {
        match fetch_feed(&channel).await {
            Ok(feed) => feed_version = Some(feed.version),
            Err(error) => latest_error = Some(error.to_string()),
        }
    }

    let update_available = match (&info.version, &feed_version) {
        (Some(installed), Some(feed)) => version_is_newer(feed, installed),
        _ => false,
    };

    Ok(DshDesktopStatus {
        installed: info.installed,
        version: info.version,
        install_path: info.install_path.map(|path| path.display().to_string()),
        channel,
        feed_version,
        update_available,
        supported,
        latest_error,
    })
}

/// 从官方 feed 下载、校验并安装 DSH Desktop。
///
/// Windows 使用 NSIS 静默安装；macOS 解压官方 zip 后把 .app 原子替换到
/// /Applications。安装完成后重新读取本地状态并返回。
#[tauri::command]
pub async fn install_dsh_desktop(
    channel: Option<String>,
    app: tauri::AppHandle,
) -> Result<DshDesktopStatus, AppError> {
    // 保留参数以匹配调用方契约；当前实现不需要触发应用级事件。
    let _ = app;

    let channel = normalize_channel(channel)?;
    platform_feed(&channel).ok_or_else(unsupported_platform)?;
    let feed = fetch_feed(&channel).await?;

    let temp_dir = tempfile::Builder::new()
        .prefix("dsh_desktop_")
        .tempdir()
        .map_err(|error| AppError::Message(format!("创建 DSH 下载临时目录失败: {error}")))?;
    let extension = if cfg!(target_os = "windows") {
        "exe"
    } else {
        "zip"
    };
    let installer_path = temp_dir.path().join(format!("dsh-installer.{extension}"));

    let digest = download_file(&feed.url, &installer_path).await?;
    verify_download(&feed, &digest)?;

    #[cfg(target_os = "windows")]
    install_windows(&installer_path)?;

    #[cfg(target_os = "macos")]
    install_macos(&installer_path)?;

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        // platform_feed 已在 Linux 等平台返回 None；这里保留显式兜底。
        return Err(unsupported_platform());
    }

    get_dsh_desktop_status().await
}

/// 卸载 DSH Desktop。Windows 走注册表里的 NSIS 卸载器；macOS 删除白名单内的 .app。
#[tauri::command]
pub async fn uninstall_dsh_desktop() -> Result<(), AppError> {
    #[cfg(target_os = "windows")]
    {
        uninstall_windows()?;
    }

    #[cfg(target_os = "macos")]
    {
        uninstall_macos()?;
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        return Err(unsupported_platform());
    }

    #[allow(unreachable_code)]
    Ok(())
}

fn unsupported_platform() -> AppError {
    AppError::localized(
        "dsh.unsupported.platform",
        "当前平台或更新渠道不支持 DSH 桌面版",
        "DSH Desktop is not supported on this platform or channel",
    )
}

fn normalize_channel(channel: Option<String>) -> Result<String, AppError> {
    let channel = channel
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| installed_channel());

    match channel.as_str() {
        "stable" | "nightly" => Ok(channel),
        _ => Err(AppError::Message(format!(
            "无效的 DSH 桌面版渠道: {channel}（仅支持 stable / nightly）"
        ))),
    }
}

/// 读取当前安装目录里的更新渠道。
fn installed_channel() -> String {
    let install_path = installed_install_path().unwrap_or_else(|| PathBuf::new());
    if install_path.as_os_str().is_empty() {
        return DEFAULT_CHANNEL.to_string();
    }

    read_channel_file(&install_path.join("resources").join("app-update.yml"))
}

fn read_channel_file(path: &Path) -> String {
    if !path.is_file() {
        return DEFAULT_CHANNEL.to_string();
    }

    let Ok(text) = std::fs::read_to_string(path) else {
        return DEFAULT_CHANNEL.to_string();
    };
    let Ok(document) = serde_yaml::from_str::<serde_yaml::Value>(&text) else {
        return DEFAULT_CHANNEL.to_string();
    };
    let Some(mapping) = document.as_mapping() else {
        return DEFAULT_CHANNEL.to_string();
    };
    let Some(channel) = yaml_string(mapping, &["channel"])
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return DEFAULT_CHANNEL.to_string();
    };

    channel.to_string()
}

/// 当前平台的安装根目录（不含 resources）。
fn installed_install_path() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        read_windows_install_info().and_then(|info| info.install_path)
    }

    #[cfg(target_os = "macos")]
    {
        let path = PathBuf::from(MAC_APP_PATH);
        path.is_dir().then_some(path)
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        None
    }
}

/// 读取本机 DSH Desktop 安装状态。
fn current_installed_info() -> InstalledInfo {
    #[cfg(target_os = "windows")]
    {
        match read_windows_install_info() {
            Some(info) => InstalledInfo {
                installed: true,
                version: info.version,
                install_path: info.install_path,
                probe_error: None,
            },
            None => InstalledInfo {
                installed: false,
                version: None,
                install_path: None,
                probe_error: None,
            },
        }
    }

    #[cfg(target_os = "macos")]
    {
        let app_path = PathBuf::from(MAC_APP_PATH);
        if !app_path.exists() {
            return InstalledInfo {
                installed: false,
                version: None,
                install_path: None,
                probe_error: None,
            };
        }

        match read_macos_version(&app_path) {
            Ok(version) => InstalledInfo {
                installed: true,
                version: Some(version),
                install_path: Some(app_path),
                probe_error: None,
            },
            Err(error) => InstalledInfo {
                installed: true,
                version: None,
                install_path: Some(app_path),
                probe_error: Some(error.to_string()),
            },
        }
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        InstalledInfo {
            installed: false,
            version: None,
            install_path: None,
            probe_error: None,
        }
    }
}

#[cfg(target_os = "windows")]
fn read_windows_install_info() -> Option<WindowsInstallInfo> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    let root = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(UNINSTALL_ROOT)
        .ok()?;
    for entry in root.enum_keys().flatten() {
        let Ok(subkey) = root.open_subkey(&entry) else {
            continue;
        };
        let Ok(display_name) = subkey.get_value::<String, _>("DisplayName") else {
            continue;
        };
        if display_name.trim() != "DeepSeek Harness" {
            continue;
        }

        let version = subkey
            .get_value::<String, _>("DisplayVersion")
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        let install_path = subkey
            .get_value::<String, _>("InstallLocation")
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        let uninstall_string = subkey
            .get_value::<String, _>("UninstallString")
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());

        return Some(WindowsInstallInfo {
            version,
            install_path,
            uninstall_string,
        });
    }

    None
}

#[cfg(target_os = "macos")]
fn read_macos_version(app_path: &Path) -> Result<String, AppError> {
    let plist = app_path.join("Contents").join("Info.plist");
    let mut command = Command::new("/usr/bin/plutil");
    command
        .args(["-extract", "CFBundleShortVersionString", "raw", "-o", "-"])
        .arg(&plist);
    let output = run_command_output_checked(&mut command, "读取 DSH Desktop 版本")?;
    let version = decode_output(&output.stdout).trim().to_string();
    if version.is_empty() {
        return Err(AppError::Message(
            "读取 DSH Desktop 版本失败: Info.plist 中 CFBundleShortVersionString 为空".to_string(),
        ));
    }
    Ok(version)
}

/// 把相对安装包地址拼到官方下载目录，绝对 http(s) 地址直接使用。
fn resolve_download_url(channel: &str, raw_url: &str) -> Result<String, AppError> {
    if raw_url.starts_with("http://") || raw_url.starts_with("https://") {
        let url = url::Url::parse(raw_url).map_err(|error| {
            AppError::Config(format!("DSH 安装包 URL 无效: {raw_url} ({error})"))
        })?;
        return Ok(url.to_string());
    }

    let base = download_base(channel).ok_or_else(unsupported_platform)?;
    let base = url::Url::parse(&base)
        .map_err(|error| AppError::Config(format!("DSH 安装包下载前缀无效: {base} ({error})")))?;
    let url = base.join(raw_url).map_err(|error| {
        AppError::Config(format!("解析 DSH 安装包相对 URL 失败: {raw_url} ({error})"))
    })?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(AppError::Config(format!(
            "DSH 安装包 URL 不是 http/https: {url}"
        )));
    }
    Ok(url.to_string())
}

/// 流式下载文件，同时计算 SHA-512 与字节数。
async fn download_file(url: &str, output_path: &Path) -> Result<DownloadDigest, AppError> {
    let client = crate::proxy::http_client::get();
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|error| AppError::Message(format!("下载 DSH 安装包失败 ({url}): {error}")))?;
    let status = response.status();
    if !status.is_success() {
        return Err(AppError::Message(format!(
            "下载 DSH 安装包失败 ({url}): HTTP {status}"
        )));
    }

    let (sender, writer) = spawn_download_writer(output_path.to_path_buf())?;
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        match chunk {
            Ok(bytes) => {
                if sender.send(DownloadMessage::Chunk(bytes.to_vec())).is_err() {
                    // 写线程已失败；停止读取，稍后取写线程的错误。
                    break;
                }
            }
            Err(error) => {
                // 写线程若已失败，这里 send 失败也没关系，最终错误来自写线程。
                let _ = sender.send(DownloadMessage::Error(error.to_string()));
                break;
            }
        }
    }
    drop(sender);

    writer
        .await
        .map_err(|error| AppError::Message(format!("DSH 下载写线程失败: {error}")))?
}

fn spawn_download_writer(
    output_path: PathBuf,
) -> std::result::Result<
    (
        mpsc::Sender<DownloadMessage>,
        tokio::task::JoinHandle<Result<DownloadDigest, AppError>>,
    ),
    AppError,
> {
    let file = std::fs::File::create(&output_path).map_err(|error| {
        AppError::Message(format!(
            "创建 DSH 下载文件失败 ({}): {error}",
            output_path.display()
        ))
    })?;
    let (sender, receiver) = mpsc::channel();

    let writer = tokio::task::spawn_blocking(move || {
        let mut hasher = Sha512::new();
        let mut file = file;
        let mut size = 0_u64;

        while let Ok(message) = receiver.recv() {
            match message {
                DownloadMessage::Chunk(bytes) => {
                    file.write_all(&bytes).map_err(|error| {
                        AppError::Message(format!(
                            "写入 DSH 安装包失败 ({}): {error}",
                            output_path.display()
                        ))
                    })?;
                    hasher.update(&bytes);
                    size = size.saturating_add(bytes.len() as u64);
                }
                DownloadMessage::Error(error) => {
                    return Err(AppError::Message(format!(
                        "读取 DSH 安装包下载流失败: {error}"
                    )));
                }
            }
        }
        file.sync_all().map_err(|error| {
            AppError::Message(format!(
                "落盘 DSH 安装包失败 ({}): {error}",
                output_path.display()
            ))
        })?;

        let digest = hasher.finalize();
        let mut sha512 = [0_u8; 64];
        sha512.copy_from_slice(&digest);
        Ok(DownloadDigest { size, sha512 })
    });

    Ok((sender, writer))
}

fn verify_download(feed: &DshFeed, digest: &DownloadDigest) -> Result<(), AppError> {
    if let Some(expected_size) = feed.size {
        if expected_size != digest.size {
            return Err(checksum_failure(format!(
                "期望 {expected_size} 字节，实际 {} 字节",
                digest.size
            )));
        }
    }

    if let Some(expected_text) = &feed.sha512 {
        let expected = STANDARD
            .decode(expected_text.trim().as_bytes())
            .map_err(|error| {
                AppError::Config(format!("解析 DSH feed 里的 sha512 失败: {error}"))
            })?;
        if expected.as_slice() != digest.sha512.as_slice() {
            let actual = STANDARD.encode(digest.sha512);
            return Err(checksum_failure(format!(
                "sha512 不匹配（期望 {expected_text}，实际 {actual}）"
            )));
        }
    }

    Ok(())
}

fn checksum_failure(detail: String) -> AppError {
    AppError::localized(
        "dsh.checksum.failed",
        format!("DSH 安装包校验失败: {detail}"),
        format!("DSH installer verification failed: {detail}"),
    )
}

#[cfg(target_os = "windows")]
fn install_windows(installer_path: &Path) -> Result<(), AppError> {
    let first = run_windows_installer_args(installer_path, &["/currentuser", "/S"]);
    if first.is_ok() {
        return Ok(());
    }

    let fallback = run_windows_installer_args(installer_path, &["/SILENT"]);
    if fallback.is_ok() {
        return Ok(());
    }

    Err(AppError::Message(format!(
        "DSH Windows 安装器执行失败；首次尝试: {first:?}；回退尝试: {fallback:?}"
    )))
}

#[cfg(target_os = "windows")]
fn run_windows_installer_args(installer_path: &Path, args: &[&str]) -> Result<(), AppError> {
    let mut command = Command::new(installer_path);
    command.args(args).creation_flags(CREATE_NO_WINDOW);
    run_command_checked(&mut command, "安装 DSH Desktop")
}

#[cfg(target_os = "windows")]
fn uninstall_windows() -> Result<(), AppError> {
    let info = read_windows_install_info()
        .ok_or_else(|| AppError::Message("未找到已安装的 DSH Desktop".to_string()))?;
    let uninstall_string = info.uninstall_string.ok_or_else(|| {
        AppError::Message("DSH Desktop 注册表信息缺少 UninstallString".to_string())
    })?;
    let uninstaller =
        executable_path_from_uninstall_string(&uninstall_string).ok_or_else(|| {
            AppError::Message(format!(
                "无法从 UninstallString 解析卸载器路径: {uninstall_string}"
            ))
        })?;

    let mut command = Command::new(&uninstaller);
    command
        .args(["/currentuser", "/S"])
        .creation_flags(CREATE_NO_WINDOW);
    run_command_checked(&mut command, "卸载 DSH Desktop")
}

#[cfg(target_os = "windows")]
fn executable_path_from_uninstall_string(raw: &str) -> Option<PathBuf> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }

    if let Some(rest) = raw.strip_prefix('"') {
        if let Some(end) = rest.find('"') {
            return Some(PathBuf::from(&rest[..end]));
        }
    }
    if let Some(rest) = raw.strip_prefix('\'') {
        if let Some(end) = rest.find('\'') {
            return Some(PathBuf::from(&rest[..end]));
        }
    }

    let lower = raw.to_ascii_lowercase();
    let end = lower.find(".exe")? + 4;
    Some(PathBuf::from(&raw[..end]))
}

#[cfg(target_os = "macos")]
fn install_macos(installer_path: &Path) -> Result<(), AppError> {
    let extract_dir = tempfile::Builder::new()
        .prefix("dsh_desktop_extract_")
        .tempdir()
        .map_err(|error| AppError::Message(format!("创建 DSH 解压临时目录失败: {error}")))?;
    let extracted = extract_dir.path().join("extracted");
    std::fs::create_dir_all(&extracted)
        .map_err(|error| AppError::Message(format!("创建 DSH 解压目录失败: {error}")))?;

    let mut unzip = Command::new("/usr/bin/ditto");
    unzip.args(["-x", "-k"]).arg(installer_path).arg(&extracted);
    run_command_checked(&mut unzip, "解压 DSH Desktop 安装包")?;

    let new_app = find_dsh_app(&extracted)
        .ok_or_else(|| AppError::Message("DSH 安装包中找不到 DSH Desktop.app".to_string()))?;
    let target = PathBuf::from(MAC_APP_PATH);
    let staging = PathBuf::from(format!(
        "/Applications/DSH Desktop.app.ccswitch-{}.tmp",
        uuid::Uuid::new_v4()
    ));
    if staging.exists() {
        let _ = fs::remove_dir_all(&staging);
    }

    let mut copy = Command::new("/usr/bin/ditto");
    copy.arg(&new_app).arg(&staging);
    let result = (|| -> Result<(), AppError> {
        run_command_checked(&mut copy, "复制 DSH Desktop.app 到 /Applications 暂存目录")?;

        if target.exists() {
            if !is_whitelisted_mac_app_path(&target) {
                return Err(AppError::Message(
                    "拒绝替换 /Applications/DSH Desktop.app：路径校验失败".to_string(),
                ));
            }
            trash_macos_app(&target)?;
        }

        fs::rename(&staging, &target).map_err(|error| {
            AppError::Message(format!("替换 /Applications/DSH Desktop.app 失败: {error}"))
        })
    })();

    if result.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    result
}

#[cfg(target_os = "macos")]
fn uninstall_macos() -> Result<(), AppError> {
    let target = PathBuf::from(MAC_APP_PATH);
    if !is_whitelisted_mac_app_path(&target) {
        return Err(AppError::Message(
            "拒绝删除 /Applications/DSH Desktop.app：路径校验失败或应用不存在".to_string(),
        ));
    }

    fs::remove_dir_all(&target)
        .map_err(|error| AppError::Message(format!("删除 DSH Desktop.app 失败: {error}")))
}

#[cfg(target_os = "macos")]
fn trash_macos_app(path: &Path) -> Result<(), AppError> {
    if !is_whitelisted_mac_app_path(path) {
        return Err(AppError::Message(
            "拒绝把 DSH Desktop.app 移到废纸篓：路径校验失败".to_string(),
        ));
    }

    let path = path
        .to_string_lossy()
        .replace('\\', "\\")
        .replace('"', "\\\"");
    let script = format!("tell application \"Finder\" to delete POSIX file \"{path}\"");
    let mut command = Command::new("/usr/bin/osascript");
    command.arg("-e").arg(script);
    run_command_checked(&mut command, "把旧版 DSH Desktop.app 移到废纸篓")
}

#[cfg(target_os = "macos")]
fn is_whitelisted_mac_app_path(path: &Path) -> bool {
    if path != Path::new(MAC_APP_PATH) {
        return false;
    }
    match fs::symlink_metadata(path) {
        Ok(metadata) => metadata.is_dir(),
        Err(_) => false,
    }
}

#[cfg(target_os = "macos")]
fn find_dsh_app(root: &Path) -> Option<PathBuf> {
    if root.file_name()?.eq_ignore_ascii_case("DSH Desktop.app") {
        return Some(root.to_path_buf());
    }

    let entries = fs::read_dir(root).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        if path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("app"))
        {
            continue;
        }
        if let Some(found) = find_dsh_app(&path) {
            return Some(found);
        }
    }
    None
}

fn run_command_checked(command: &mut Command, context: &str) -> Result<(), AppError> {
    run_command_output_checked(command, context).map(|_| ())
}

fn run_command_output_checked(command: &mut Command, context: &str) -> Result<Output, AppError> {
    let program = PathBuf::from(command.get_program());
    if !program.is_file() {
        return Err(AppError::Message(format!(
            "{context}: 外部命令不存在 ({})",
            program.display()
        )));
    }

    let output = command.output().map_err(|error| {
        AppError::Message(format!(
            "{context}: 执行外部命令失败 ({}): {error}",
            program.display()
        ))
    })?;
    if output.status.success() {
        return Ok(output);
    }

    let code = output
        .status
        .code()
        .map(|code| code.to_string())
        .unwrap_or_else(|| "unknown".to_string());
    Err(AppError::Message(format!(
        "{context} 失败 (exit code {code}): {}",
        format_output_detail(&output)
    )))
}

fn format_output_detail(output: &Output) -> String {
    let stdout = last_lines(decode_output(&output.stdout).trim(), 4);
    let stderr = last_lines(decode_output(&output.stderr).trim(), 4);
    if stdout.is_empty() && stderr.is_empty() {
        return "未捕获 stdout/stderr".to_string();
    }
    if stderr.is_empty() {
        return stdout;
    }
    if stdout.is_empty() {
        return stderr;
    }
    format!("stdout: {stdout}; stderr: {stderr}")
}

fn decode_output(bytes: &[u8]) -> String {
    super::misc::decode_command_output(bytes)
}

fn last_lines(text: &str, count: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(count);
    lines[start..].join("\n")
}

fn yaml_string<'a>(mapping: &'a serde_yaml::Mapping, keys: &[&str]) -> Option<&'a str> {
    for key in keys {
        if let Some(value) = mapping.get(&serde_yaml::Value::String((*key).to_string())) {
            if let Some(text) = value.as_str() {
                return Some(text);
            }
        }
    }
    None
}

fn yaml_sequence<'a>(
    mapping: &'a serde_yaml::Mapping,
    keys: &[&str],
) -> Option<&'a serde_yaml::Sequence> {
    for key in keys {
        if let Some(value) = mapping.get(&serde_yaml::Value::String((*key).to_string())) {
            if let Some(sequence) = value.as_sequence() {
                return Some(sequence);
            }
        }
    }
    None
}

fn yaml_u64(mapping: &serde_yaml::Mapping, keys: &[&str]) -> Option<u64> {
    for key in keys {
        let Some(value) = mapping.get(&serde_yaml::Value::String((*key).to_string())) else {
            continue;
        };
        if let Some(number) = value.as_u64() {
            return Some(number);
        }
        if let Some(text) = value.as_str() {
            if let Ok(number) = text.trim().parse::<u64>() {
                return Some(number);
            }
        }
    }
    None
}

/// 简化的 Semver 比较：数字段按数值比较，预发布段按 semver 规则比较，忽略 build metadata。
/// 版本无法解析时保守返回 false，避免把脏 feed 当成可更新版本。
fn version_is_newer(candidate: &str, current: &str) -> bool {
    let (Some(candidate), Some(current)) = (parse_semver(candidate), parse_semver(current)) else {
        return false;
    };

    let core = compare_number_slices(&candidate.0, &current.0);
    if core != std::cmp::Ordering::Equal {
        return core == std::cmp::Ordering::Greater;
    }

    match (&candidate.1, &current.1) {
        (None, None) => false,
        (Some(_), None) => false,
        (None, Some(_)) => true,
        (Some(candidate_pre), Some(current_pre)) => {
            compare_prerelease(candidate_pre, current_pre) == std::cmp::Ordering::Greater
        }
    }
}

fn parse_semver(value: &str) -> Option<(Vec<u64>, Option<String>)> {
    let value = value.trim();
    let value = value.split('+').next()?;
    let (core, pre) = match value.split_once('-') {
        Some((core, pre)) => (core, Some(pre.to_string())),
        None => (value, None),
    };

    let numbers = core
        .split('.')
        .map(|part| part.trim().parse::<u64>().ok())
        .collect::<Option<Vec<u64>>>()?;
    if numbers.is_empty() {
        return None;
    }

    Some((numbers, pre))
}

fn compare_number_slices(left: &[u64], right: &[u64]) -> std::cmp::Ordering {
    for (left, right) in left.iter().zip(right.iter()) {
        let ordering = left.cmp(right);
        if ordering != std::cmp::Ordering::Equal {
            return ordering;
        }
    }
    left.len().cmp(&right.len())
}

fn compare_prerelease(left: &str, right: &str) -> std::cmp::Ordering {
    let left_parts: Vec<&str> = left.split('.').collect();
    let right_parts: Vec<&str> = right.split('.').collect();
    for (left, right) in left_parts.iter().zip(right_parts.iter()) {
        let ordering = match (left.parse::<u64>().ok(), right.parse::<u64>().ok()) {
            (Some(left), Some(right)) => left.cmp(&right),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => left.cmp(right),
        };
        if ordering != std::cmp::Ordering::Equal {
            return ordering;
        }
    }
    left_parts.len().cmp(&right_parts.len())
}
