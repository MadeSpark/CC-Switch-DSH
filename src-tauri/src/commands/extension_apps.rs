//! 只读的第三方应用安装探测。
//!
//! 「应用」页里的 Trae CN 只显示安装状态：它的安装与更新由官方安装器负责，
//! CC Switch 既不代装也不代升级（避免和官方自更新打架）。所以这里只做一次
//! 只读探测：Windows 查卸载注册表项，macOS 读 .app 的 Info.plist。

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopAppStatus {
    /// 是否检测到已安装。
    pub installed: bool,
    /// 探测到的版本号（探测不到就是 None，不报错）。
    pub version: Option<String>,
    /// 安装位置（可能为空）。
    pub location: Option<String>,
}

impl DesktopAppStatus {
    fn missing() -> Self {
        Self {
            installed: false,
            version: None,
            location: None,
        }
    }
}

/// Trae CN 的安装状态。只读，不写任何配置。
#[tauri::command]
pub async fn get_trae_cn_desktop_status() -> Result<DesktopAppStatus, String> {
    Ok(probe_trae_cn())
}

#[cfg(target_os = "windows")]
fn probe_trae_cn() -> DesktopAppStatus {
    use winreg::enums::{
        HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY,
    };
    use winreg::RegKey;

    const UNINSTALL: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall";
    const UNINSTALL_WOW: &str =
        "Software\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall";
    // 用户级安装（Trae CN 的默认方式）在 HKCU；机器级安装在 HKLM 的两个视图里。
    let candidates: [(isize, &str, u32); 4] = [
        (HKEY_CURRENT_USER, UNINSTALL, KEY_READ),
        (HKEY_LOCAL_MACHINE, UNINSTALL, KEY_READ | KEY_WOW64_64KEY),
        (HKEY_LOCAL_MACHINE, UNINSTALL, KEY_READ | KEY_WOW64_32KEY),
        (HKEY_LOCAL_MACHINE, UNINSTALL_WOW, KEY_READ),
    ];

    for (root, path, flags) in candidates {
        let Ok(uninstall) = RegKey::predef(root).open_subkey_with_flags(path, flags) else {
            continue;
        };
        for entry in uninstall.enum_keys().flatten() {
            let Ok(key) = uninstall.open_subkey_with_flags(&entry, flags) else {
                continue;
            };
            let display_name = key
                .get_value::<String, _>("DisplayName")
                .unwrap_or_default();
            let normalized = display_name.trim().to_ascii_lowercase();
            // 「TRAE CN (User)」是当前版本登记的显示名；也接受不带后缀的写法。
            if normalized != "trae cn" && !normalized.starts_with("trae cn (") {
                continue;
            }
            let version = key
                .get_value::<String, _>("DisplayVersion")
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty());
            let location = key
                .get_value::<String, _>("InstallLocation")
                .ok()
                .map(|value| value.trim().trim_matches('"').to_string())
                .filter(|value| !value.is_empty());
            return DesktopAppStatus {
                installed: true,
                version,
                location,
            };
        }
    }

    DesktopAppStatus::missing()
}

#[cfg(target_os = "macos")]
fn probe_trae_cn() -> DesktopAppStatus {
    let bundle = std::path::Path::new("/Applications/Trae CN.app");
    let plist = bundle.join("Contents/Info.plist");
    if !plist.exists() {
        return DesktopAppStatus::missing();
    }
    let version = std::process::Command::new("/usr/bin/plutil")
        .args(["-extract", "CFBundleShortVersionString", "raw", "-o", "-"])
        .arg(&plist)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
        .filter(|value| !value.is_empty());
    DesktopAppStatus {
        installed: true,
        version,
        location: Some(bundle.display().to_string()),
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn probe_trae_cn() -> DesktopAppStatus {
    DesktopAppStatus::missing()
}
