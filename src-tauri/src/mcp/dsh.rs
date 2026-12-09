//! DeepSeek Harness 的 MCP 投影层。
//!
//! DSH 没有独立的 mcp.json：MCP 服务器由 `@deepseek-ai/dsh-mcp-manager`
//! 插件（loader id `mcp-manager`，由 web-app bundle 引入）按
//! `config.servers` 声明，而用户唯一可写的配置面是
//! `$DSH_HOME/profiles/<profile>/cordis.patch.yml`。因此这里对该 patch 层里
//! `mcp-manager` 条目的 `config:` 子树做定点改写，文件其余部分（其它插件、
//! 注释、未知 YAML 标签）保持逐字节不变。
//!
//! 条目结构（`ServerEntrySchema`，见 DSH 的 dsh-mcp-manager）：
//! `transport: "stdio" | "streamable-http"` 必填，
//! stdio 用 `command/args/env/cwd`，远端用 `url/headers`，另有 `enabled`、
//! 各超时与 `reconnect`。这里只写 CCS 有信息的那几个字段，
//! 其余字段（用户手写的超时、重连策略）在合并时保留。

use crate::app_config::{McpApps, McpServer};
use crate::deepseek_harness_patch as patch;
use crate::error::AppError;
use crate::store::AppState;
use serde_json::{json, Map, Value};
use std::sync::Mutex;

static WRITE_LOCK: Mutex<()> = Mutex::new(());

/// 由 web-app bundle 声明的 loader id 与 npm 包名。
const ENTRY_ID: &str = "mcp-manager";
const ENTRY_NAME: &str = "@deepseek-ai/dsh-mcp-manager";

fn patch_path() -> std::path::PathBuf {
    crate::deepseek_harness_config::get_patch_path()
}

/// 读出 `config` 里现有的 `servers` 映射。
fn read_servers(path: &std::path::Path) -> Result<Map<String, Value>, AppError> {
    let Some(config) = patch::read_entry_config(path, ENTRY_ID)? else {
        return Ok(Map::new());
    };
    let Value::Object(config) = config else {
        return Err(AppError::Config(format!(
            "DeepSeek Harness 的 '{ENTRY_ID}' 条目 config 必须是对象"
        )));
    };
    parse_servers(config.get("servers").cloned())
}

/// 解析 `servers` 的存储形态。
///
/// 正常是 YAML 映射；但 patch 层里也可能是 JSON 字符串（例如
/// `servers: "{}"`，历史配置或手工编辑遗留）。字符串能解析成 JSON 对象时
/// 按对象处理，写回时统一改写成真正的映射，符合 DSH `Config.servers` 的
/// 字典 schema。
fn parse_servers(value: Option<Value>) -> Result<Map<String, Value>, AppError> {
    match value {
        None | Some(Value::Null) => Ok(Map::new()),
        Some(Value::Object(servers)) => Ok(servers),
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return Ok(Map::new());
            }
            match serde_json::from_str::<Value>(trimmed) {
                Ok(Value::Object(servers)) => Ok(servers),
                _ => Err(servers_type_error()),
            }
        }
        Some(_) => Err(servers_type_error()),
    }
}

fn servers_type_error() -> AppError {
    AppError::Config("DeepSeek Harness 的 mcp-manager.servers 必须是对象".to_string())
}

fn sync_file(path: &std::path::Path, id: &str, spec: Option<&Value>) -> Result<(), AppError> {
    let mut config = match patch::read_entry_config(path, ENTRY_ID)? {
        None => Map::new(),
        Some(Value::Object(config)) => config,
        Some(_) => {
            return Err(AppError::Config(format!(
                "DeepSeek Harness 的 '{ENTRY_ID}' 条目 config 必须是对象"
            )))
        }
    };
    let mut servers = parse_servers(config.remove("servers"))?;
    if let Some(spec) = spec {
        super::validation::validate_server_spec(spec)?;
        let mut entry = dsh_entry(spec)?;
        // 保留用户手写的超时、重连等字段，只覆盖 CCS 负责的部分。
        if let Some(previous) = servers.get(id).and_then(Value::as_object) {
            for (key, value) in previous {
                if !DSH_MANAGED_FIELDS.contains(&key.as_str()) {
                    entry.insert(key.clone(), value.clone());
                }
            }
        }
        servers.insert(id.to_string(), Value::Object(entry));
    } else {
        servers.remove(id);
    }
    config.insert("servers".to_string(), Value::Object(servers));
    patch::write_entry_config(path, ENTRY_ID, ENTRY_NAME, &Value::Object(config))
}

/// CCS 拥有的字段：合并时先丢弃旧值，避免切换传输方式后残留上个方式的键。
const DSH_MANAGED_FIELDS: [&str; 12] = [
    "transport",
    "command",
    "args",
    "env",
    "cwd",
    "url",
    "headers",
    "enabled",
    "toolCallTimeoutMs",
    "startupTimeoutMs",
    "closeTimeoutMs",
    "reconnect",
];

fn dsh_entry(spec: &Value) -> Result<Map<String, Value>, AppError> {
    let object = spec
        .as_object()
        .ok_or_else(|| AppError::McpValidation("MCP 服务器连接定义必须为 JSON 对象".into()))?;
    let transport = object
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("stdio");
    let mut entry = Map::new();
    if transport == "stdio" {
        entry.insert("transport".into(), json!("stdio"));
        let command = object
            .get("command")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default();
        if command.is_empty() {
            return Err(AppError::McpValidation(
                "stdio 类型的 MCP 服务器缺少 command 字段".into(),
            ));
        }
        entry.insert("command".into(), json!(command));
        entry.insert(
            "args".into(),
            object.get("args").cloned().unwrap_or_else(|| json!([])),
        );
        entry.insert(
            "env".into(),
            object.get("env").cloned().unwrap_or_else(|| json!({})),
        );
        if let Some(cwd) = object.get("cwd").and_then(Value::as_str) {
            if !cwd.trim().is_empty() {
                entry.insert("cwd".into(), json!(cwd));
            }
        }
    } else {
        // DSH 只支持 stdio 与 streamable-http；CCS 的 sse 快照按 streamable-http 投递。
        entry.insert("transport".into(), json!("streamable-http"));
        let url = object
            .get("url")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default();
        if url.is_empty() {
            return Err(AppError::McpValidation(
                "远端 MCP 服务器缺少 url 字段".into(),
            ));
        }
        entry.insert("url".into(), json!(url));
        if let Some(headers) = object.get("headers") {
            entry.insert("headers".into(), headers.clone());
        }
    }
    entry.insert("enabled".into(), json!(true));
    Ok(entry)
}

/// 写入 DSH 的 live 配置（不涉及数据库）。
pub fn sync(id: &str, spec: Option<&Value>) -> Result<(), AppError> {
    let _guard = WRITE_LOCK
        .lock()
        .map_err(|error| AppError::Message(error.to_string()))?;
    sync_file(&patch_path(), id, spec)
}

/// 磁盘先行、数据库后提交：任一步失败都回滚磁盘。
pub(crate) fn sync_and_commit<T>(
    id: &str,
    spec: Option<&Value>,
    commit: impl FnOnce() -> Result<T, AppError>,
) -> Result<T, AppError> {
    let _guard = WRITE_LOCK
        .lock()
        .map_err(|error| AppError::Message(error.to_string()))?;
    let path = patch_path();
    crate::mcode_config::write_and_commit(&path, || sync_file(&path, id, spec), commit)
}

/// 从 DSH 的 patch 层导入服务器（冲突项跳过）。
pub fn import(state: &AppState) -> Result<usize, AppError> {
    let servers = read_servers(&patch_path())?;
    let mut existing = state.db.get_all_mcp_servers()?;
    let mut imported = 0;
    let mut skipped = Vec::new();
    for (id, entry) in servers {
        let Some(object) = entry.as_object() else {
            skipped.push(format!("'{id}'：条目不是对象"));
            continue;
        };
        let enabled = object
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let mut spec = Map::new();
        let stdio = object.get("transport").and_then(Value::as_str) == Some("stdio");
        if stdio {
            spec.insert("type".into(), json!("stdio"));
            if let Some(command) = object.get("command") {
                spec.insert("command".into(), command.clone());
            }
            if let Some(args) = object.get("args") {
                spec.insert("args".into(), args.clone());
            }
            if let Some(env) = object.get("env") {
                spec.insert("env".into(), env.clone());
            }
            if let Some(cwd) = object.get("cwd").and_then(Value::as_str) {
                if !cwd.trim().is_empty() {
                    spec.insert("cwd".into(), json!(cwd));
                }
            }
        } else {
            spec.insert("type".into(), json!("http"));
            if let Some(url) = object.get("url") {
                spec.insert("url".into(), url.clone());
            }
            if let Some(headers) = object.get("headers") {
                spec.insert("headers".into(), headers.clone());
            }
        }
        let spec = Value::Object(spec);
        if super::validation::validate_server_spec(&spec).is_err() {
            skipped.push(format!("'{id}'：传输配置不完整"));
            continue;
        }
        let server = if let Some(mut server) = existing.shift_remove(&id) {
            if transport_spec(&server.server) != transport_spec(&spec) {
                skipped.push(format!("'{id}'：与已有服务器冲突"));
                continue;
            }
            server.apps.deepseek_harness = enabled;
            server
        } else {
            imported += 1;
            McpServer {
                id: id.clone(),
                name: id,
                server: spec,
                apps: McpApps {
                    deepseek_harness: enabled,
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
            "已导入 {imported} 个 DeepSeek Harness MCP 服务器，跳过 {}。原生配置未被修改。",
            skipped.join("；")
        )))
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_servers_accepts_json_string_form() {
        let servers = parse_servers(Some(json!("{\"alpha\":{\"transport\":\"stdio\"}}")));
        let servers = servers.expect("JSON 字符串形态应被接受");
        assert_eq!(servers.len(), 1);
        assert!(servers.contains_key("alpha"));
    }

    #[test]
    fn parse_servers_accepts_missing_and_empty_string() {
        assert!(parse_servers(None).expect("缺失按空映射").is_empty());
        assert!(parse_servers(Some(json!("")))
            .expect("空串按空映射")
            .is_empty());
    }

    #[test]
    fn parse_servers_rejects_scalar_form() {
        assert!(parse_servers(Some(json!(42))).is_err());
        assert!(parse_servers(Some(json!("[]"))).is_err());
    }
}
