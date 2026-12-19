//! Trae CN 的 MCP 投影层。
//!
//! Trae CN 把全部 MCP 服务器集中在 `%APPDATA%\\Trae CN\\User\\mcp.json`
//! （macOS 为 `~/Library/Application Support/Trae CN/User/mcp.json`），
//! 结构是社区通用的 `{ "mcpServers": { "<name>": { ... } } }`。
//!
//! 与 Claude/Codex 等适配器不同，Trae CN 的条目没有 `enabled` 开关：
//! 服务器存在即启用，移除即停用。用户可能通过 Trae 的 UI 写入我们没有见过的
//! 字段（例如 `oauth`，或 UI 侧新增字段），因此这里的写入方式是
//! 「剥离传输字段后合并」，而不是整条覆盖。

use crate::app_config::{McpApps, McpServer};
use crate::config::atomic_write_private;
use crate::error::AppError;
use crate::store::AppState;
use serde_json::{json, Value};
use std::{fs, path::Path, sync::Mutex};

static WRITE_LOCK: Mutex<()> = Mutex::new(());

/// 由 CC Switch 管理的传输字段：写入时先剔除旧值，再叠加新值。
const TRANSPORT_FIELDS: [&str; 7] = ["command", "args", "env", "cwd", "url", "headers", "type"];

fn config_path() -> std::path::PathBuf {
    crate::services::trae_cn::user_data_dir().join("mcp.json")
}

fn read(path: &Path) -> Result<Value, AppError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(json!({ "mcpServers": {} }))
        }
        Err(error) => return Err(AppError::io(path, error)),
    };
    let value: Value = serde_json::from_str(&text).map_err(|_| {
        // 解析失败时绝不覆盖用户的文件：Trae 可能正在写它，或用我们没预期的格式。
        AppError::Config(format!(
            "无法解析 Trae CN 的 MCP 配置文件 {}；为避免破坏现有配置，CC Switch 未做任何写入",
            path.display()
        ))
    })?;
    if !value.is_object() || value.get("mcpServers").is_some_and(Value::is_object) {
        return Ok(value);
    }
    if value.get("mcpServers").is_none() {
        return Ok(value);
    }
    Err(AppError::Config(format!(
        "Trae CN 的 {} 中 mcpServers 必须是对象",
        path.display()
    )))
}

fn sync_file(path: &Path, id: &str, spec: Option<&Value>) -> Result<(), AppError> {
    let mut document = read(path)?;
    if document.get("mcpServers").is_none() {
        document["mcpServers"] = json!({});
    }
    let servers = document["mcpServers"]
        .as_object_mut()
        .ok_or_else(|| AppError::Config("Trae CN 的 mcpServers 必须是对象".to_string()))?;
    if let Some(spec) = spec {
        super::validation::validate_server_spec(spec)?;
        let mut merged = servers.get(id).cloned().unwrap_or_else(|| json!({}));
        let object = merged
            .as_object_mut()
            .ok_or_else(|| AppError::Config(format!("Trae CN 中 '{id}' 的 MCP 条目不是对象")))?;
        for field in TRANSPORT_FIELDS {
            object.remove(field);
        }
        let incoming = spec
            .as_object()
            .ok_or_else(|| AppError::McpValidation("MCP 服务器连接定义必须为 JSON 对象".into()))?;
        for (key, value) in incoming {
            // 统一快照里的 type 是 CC Switch 的内部字段，Trae CN 靠字段有无判断传输方式。
            if key == "type" {
                continue;
            }
            object.insert(key.clone(), value.clone());
        }
        servers.insert(id.to_string(), merged);
    } else {
        servers.remove(id);
    }
    atomic_write_private(
        path,
        serde_json::to_string_pretty(&document)
            .map_err(|error| AppError::Config(error.to_string()))?
            .as_bytes(),
    )
}

/// 写入 Trae CN 的 live 配置（不涉及数据库）。
pub fn sync(id: &str, spec: Option<&Value>) -> Result<(), AppError> {
    let _guard = WRITE_LOCK
        .lock()
        .map_err(|error| AppError::Message(error.to_string()))?;
    let path = config_path();
    sync_file(&path, id, spec)
}

/// 磁盘先行、数据库后提交：任一步失败都回滚磁盘，避免两边不一致。
#[allow(dead_code)]
pub(crate) fn sync_and_commit<T>(
    id: &str,
    spec: Option<&Value>,
    commit: impl FnOnce() -> Result<T, AppError>,
) -> Result<T, AppError> {
    let _guard = WRITE_LOCK
        .lock()
        .map_err(|error| AppError::Message(error.to_string()))?;
    let path = config_path();
    crate::mcode_config::write_and_commit(&path, || sync_file(&path, id, spec), commit)
}

/// 从 Trae CN 的 live 配置导入服务器（冲突项跳过）。
pub fn import(state: &AppState) -> Result<usize, AppError> {
    let document = read(&config_path())?;
    let mut existing = state.db.get_all_mcp_servers()?;
    let mut imported = 0;
    let mut skipped = Vec::new();
    for (id, native) in document["mcpServers"].as_object().into_iter().flatten() {
        let mut spec = native.clone();
        if let Some(object) = spec.as_object_mut() {
            object.remove("oauth");
            object.remove("enabled");
            // 没有 type 时按 stdio 处理（与校验器一致）。
            if object.get("type").is_none() {
                let remote = object
                    .get("url")
                    .and_then(Value::as_str)
                    .is_some_and(|url| !url.trim().is_empty());
                if remote {
                    object.insert("type".into(), json!("http"));
                } else {
                    object.insert("type".into(), json!("stdio"));
                }
            }
        }
        if super::validation::validate_server_spec(&spec).is_err() {
            skipped.push(format!("'{id}'：传输配置不完整"));
            continue;
        }
        let server = if let Some(mut server) = existing.shift_remove(id) {
            if transport_spec(&server.server) != transport_spec(&spec) {
                skipped.push(format!("'{id}'：与已有服务器冲突"));
                continue;
            }
            server.apps.trae_cn = true;
            server
        } else {
            imported += 1;
            McpServer {
                id: id.clone(),
                name: id.clone(),
                server: spec,
                apps: McpApps {
                    trae_cn: true,
                    ..Default::default()
                },
                description: None,
                homepage: None,
                docs: None,
                tags: vec![],
            }
        };
        state.db.save_mcp_server(&server)?;
    }
    if skipped.is_empty() {
        Ok(imported)
    } else {
        Err(AppError::InvalidInput(format!(
            "已导入 {imported} 个 Trae CN MCP 服务器，跳过 {}。原生配置未被修改。",
            skipped.join("；")
        )))
    }
}

/// 只比较「连接定义」，忽略 UI 侧附加字段。
fn transport_spec(spec: &Value) -> Value {
    let object = spec.as_object();
    let get = |key: &str| object.and_then(|object| object.get(key)).cloned();
    json!({
        "type": get("type"),
        "command": get("command"),
        "args": get("args"),
        "env": get("env"),
        "url": get("url"),
        "headers": get("headers"),
    })
}
