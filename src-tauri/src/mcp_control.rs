//! 内置「预设 MCP」的 stdio 服务实现。
//!
//! CC Switch 每次启动都会在 MCP 列表里补齐一个固定 id 为 `ccs-mcp-manager` 的条目，
//! 它指向当前可执行文件并带 `--mcp-control` 参数。当进程以该参数启动时，本模块接管
//! stdin/stdout，用 MCP（JSON-RPC 2.0）协议提供一组工具，让任意 agent 直接管理 CC Switch
//! 中登记的所有 MCP 服务器（内置预设自身除外）。
//!
//! 设计要点：
//! - 不启动 GUI、不初始化 Tauri runtime，因此即使 CC Switch 没在运行也能独立工作；
//! - 所有写入都复用 `McpService`，与界面操作走同一条路径（数据库 + 各应用 live 配置一起更新）；
//! - stdout 只输出协议消息，诊断信息一律走 stderr，避免污染握手。

use std::io::{self, BufRead, Write};
use std::str::FromStr;
use std::sync::Arc;

use serde_json::{json, Map, Value};

use crate::app_config::{AppType, McpApps, McpServer};
use crate::database::Database;
use crate::services::McpService;
use crate::store::AppState;

/// 客户端没有声明协议版本时使用的默认值
const DEFAULT_PROTOCOL_VERSION: &str = "2024-11-05";

/// 预设 MCP 的固定 id
const PRESET_MCP_ID: &str = "ccs-mcp-manager";

/// 是否是预设条目（该条目由 CC Switch 自己维护，工具接口不得改动）
fn is_preset_id(id: &str) -> bool {
    id == PRESET_MCP_ID
}

/// 预设 MCP 受保护的统一提示
const PRESET_LOCKED: &str =
    "预设 MCP（ccs-mcp-manager）由 CC Switch 内置维护，不能通过此接口修改或删除";

/// 当前进程是否以「预设 MCP 控制模式」启动
pub fn is_control_invocation() -> bool {
    std::env::args_os()
        .skip(1)
        .any(|arg| arg == "--mcp-control")
}

/// 控制模式入口：初始化数据库后进入 stdio 主循环，返回进程退出码。
pub fn run() -> i32 {
    let db = match Database::init() {
        Ok(db) => Arc::new(db),
        Err(err) => {
            eprintln!("[ccs-mcp-control] 数据库初始化失败: {err}");
            return 1;
        }
    };


    let state = AppState::new(db);
    serve(&state, io::stdin().lock(), io::stdout().lock())
}

/// 主循环：读到一条消息就处理一条，支持换行分隔与 Content-Length 两种分帧。
fn serve<R: BufRead, W: Write>(state: &AppState, mut reader: R, mut writer: W) -> i32 {
    let mut framed = false;
    loop {
        let message = match read_message(&mut reader, &mut framed) {
            Ok(Some(message)) => message,
            Ok(None) => return 0,
            Err(err) => {
                eprintln!("[ccs-mcp-control] 读取输入失败: {err}");
                return 1;
            }
        };

        let Some(response) = handle_message(state, &message) else {
            continue;
        };

        if let Err(err) = write_message(&mut writer, &response, framed) {
            eprintln!("[ccs-mcp-control] 写出响应失败: {err}");
            return 1;
        }
    }
}

/// 读取一条 JSON-RPC 消息。返回 `Ok(None)` 表示 stdin 已关闭。
fn read_message<R: BufRead>(reader: &mut R, framed: &mut bool) -> io::Result<Option<Value>> {
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            return Ok(None);
        }

        let trimmed = line.trim_end_matches(['\r', '\n']).trim();
        if trimmed.is_empty() {
            continue;
        }

        if trimmed.to_ascii_lowercase().starts_with("content-length:") {
            let length: usize = trimmed[15..]
                .trim()
                .parse()
                .map_err(|_| invalid_data("Content-Length 头解析失败"))?;
            *framed = true;

            // 跳过剩余头部，直到空行
            let mut header = String::new();
            loop {
                header.clear();
                if reader.read_line(&mut header)? == 0 {
                    return Ok(None);
                }
                if header.trim_end_matches(['\r', '\n']).trim().is_empty() {
                    break;
                }
            }

            let mut buffer = vec![0u8; length];
            reader.read_exact(&mut buffer)?;
            let value = serde_json::from_slice(&buffer).map_err(invalid_data)?;
            return Ok(Some(value));
        }

        // 单行 JSON；无法解析时忽略该行（部分客户端会先输出自己的日志）
        match serde_json::from_str::<Value>(trimmed) {
            Ok(value) => return Ok(Some(value)),
            Err(err) => {
                eprintln!("[ccs-mcp-control] 忽略无法解析的输入: {err}");
                continue;
            }
        }
    }
}

/// 写出一条 JSON-RPC 消息
fn write_message<W: Write>(writer: &mut W, value: &Value, framed: bool) -> io::Result<()> {
    let body = serde_json::to_vec(value).map_err(invalid_data)?;
    if framed {
        write!(writer, "Content-Length: {}\r\n\r\n", body.len())?;
        writer.write_all(&body)?;
    } else {
        writer.write_all(&body)?;
        writer.write_all(b"\n")?;
    }
    writer.flush()
}

fn invalid_data(err: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, err.to_string())
}

/// 处理单条消息，返回需要写回的响应（通知类消息返回 None）
fn handle_message(state: &AppState, message: &Value) -> Option<Value> {
    let method = message
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();

    // 没有 id 的是通知（initialized / cancelled 等），按协议不回响应
    let id = message.get("id").cloned()?;
    let params = message.get("params").cloned().unwrap_or(Value::Null);

    let result = match method {
        "initialize" => Ok(initialize_result(&params)),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tool_definitions() })),
        "tools/call" => Ok(call_tool_result(state, &params)),
        "resources/list" => Ok(json!({ "resources": [] })),
        "resources/templates/list" => Ok(json!({ "resourceTemplates": [] })),
        "prompts/list" => Ok(json!({ "prompts": [] })),
        "logging/setLevel" => Ok(json!({})),
        other => Err(RpcError::method_not_found(other)),
    };

    Some(match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err(err) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": err.code, "message": err.message },
        }),
    })
}

fn initialize_result(params: &Value) -> Value {
    let version = params
        .get("protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_PROTOCOL_VERSION);

    json!({
        "protocolVersion": version,
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": {
            "name": "ccs-mcp-manager",
            "title": "CC Switch MCP 管理",
            "version": env!("CARGO_PKG_VERSION"),
        },
        "instructions": "该 MCP 由 CC Switch 内置。ccs_mcp_* 工具列出、查看、新增、修改、删除 CC Switch 中管理的 MCP 服务器；ccs_skill_* 工具管理技能库（列出、安装、卸载、启停部署、同步、检查更新、发现与搜索、导入未管理技能）。内置预设 ccs-mcp-manager 自身受保护，不可修改或删除。",
    })
}

fn call_tool_result(state: &AppState, params: &Value) -> Value {
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return tool_error("tools/call 缺少工具名");
    };
    let arguments = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));

    match dispatch(state, name, &arguments) {
        Ok(value) => tool_ok(value),
        Err(message) => tool_error(&message),
    }
}

fn tool_ok(value: Value) -> Value {
    let text = serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string());
    json!({ "content": [ { "type": "text", "text": text } ] })
}

fn tool_error(message: &str) -> Value {
    json!({ "content": [ { "type": "text", "text": message } ], "isError": true })
}

/// 路由到具体工具实现。Err 里的文案会作为 tool 级错误返回给调用方。
fn dispatch(state: &AppState, name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "ccs_mcp_list" => tool_list(state),
        "ccs_mcp_get" => tool_get(state, args),
        "ccs_mcp_add" => tool_add(state, args),
        "ccs_mcp_update" => tool_update(state, args),
        "ccs_mcp_set_apps" => tool_set_apps(state, args),
        "ccs_mcp_delete" => tool_delete(state, args),
        "ccs_mcp_sync" => tool_sync(state, args),
        "ccs_mcp_apps" => Ok(app_catalog()),
        other if crate::skill_control::handles(other) => {
            crate::skill_control::dispatch(state, other, args)
        }
        other => Err(format!("未知工具: {other}")),
    }
}

// ============================================================================
// 工具实现
// ============================================================================

fn tool_list(state: &AppState) -> Result<Value, String> {
    let servers = load_all(state)?;
    let items: Vec<Value> = servers.values().map(summary).collect();
    Ok(json!({ "total": items.len(), "servers": items }))
}

fn tool_get(state: &AppState, args: &Value) -> Result<Value, String> {
    let id = required_str(args, "id")?;
    let server = load_one(state, &id)?;
    let mut value = summary(&server);
    if let Some(obj) = value.as_object_mut() {
        obj.insert("spec".to_string(), server.server.clone());
        obj.insert("homepage".to_string(), json!(server.homepage));
        obj.insert("docs".to_string(), json!(server.docs));
    }
    Ok(value)
}

fn tool_add(state: &AppState, args: &Value) -> Result<Value, String> {
    let id = required_str(args, "id")?;
    if is_preset_id(&id) {
        return Err(PRESET_LOCKED.to_string());
    }
    if load_all(state)?.contains_key(&id) {
        return Err(format!("MCP 服务器 '{id}' 已存在；修改请用 ccs_mcp_update"));
    }

    let name = args
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or(&id)
        .to_string();
    let spec = args
        .get("server")
        .ok_or_else(|| "缺少 server 字段（MCP 连接定义对象）".to_string())?;
    crate::mcp::validation::validate_server_spec(spec).map_err(|err| err.to_string())?;

    let mut apps = McpApps::default();
    match args.get("apps") {
        Some(value) => apply_apps_patch(&mut apps, value)?,
        // 未指定时默认全部开启：各适配器会自动跳过未安装的应用
        None => {
            for app in managed_apps() {
                apps.set_enabled_for(&app, true);
            }
        }
    }

    let server = McpServer {
        id: id.clone(),
        name,
        server: spec.clone(),
        apps,
        description: args
            .get("description")
            .and_then(Value::as_str)
            .map(str::to_string),
        homepage: args
            .get("homepage")
            .and_then(Value::as_str)
            .map(str::to_string),
        docs: args.get("docs").and_then(Value::as_str).map(str::to_string),
        tags: tags_arg(args)?,
    };

    McpService::upsert_server(state, server).map_err(|err| err.to_string())?;
    Ok(json!({
        "ok": true,
        "id": id,
        "message": "已新增该 MCP 服务器并同步到启用的应用",
    }))
}

fn tool_update(state: &AppState, args: &Value) -> Result<Value, String> {
    let id = required_str(args, "id")?;
    if is_preset_id(&id) {
        return Err(PRESET_LOCKED.to_string());
    }
    let mut server = load_one(state, &id)?;

    if let Some(value) = args.get("name") {
        server.name = value
            .as_str()
            .ok_or_else(|| "name 必须是字符串".to_string())?
            .to_string();
    }
    if let Some(value) = args.get("server") {
        crate::mcp::validation::validate_server_spec(value).map_err(|err| err.to_string())?;
        server.server = value.clone();
    }
    if let Some(value) = args.get("apps") {
        apply_apps_patch(&mut server.apps, value)?;
    }
    for (key, slot) in [
        ("description", 0usize),
        ("homepage", 1usize),
        ("docs", 2usize),
    ] {
        if let Some(value) = args.get(key) {
            let text = if value.is_null() {
                None
            } else {
                Some(
                    value
                        .as_str()
                        .ok_or_else(|| format!("{key} 必须是字符串或 null"))?
                        .to_string(),
                )
            };
            match slot {
                0 => server.description = text,
                1 => server.homepage = text,
                _ => server.docs = text,
            }
        }
    }
    if args.get("tags").is_some() {
        server.tags = tags_arg(args)?;
    }

    McpService::upsert_server(state, server).map_err(|err| err.to_string())?;
    Ok(json!({ "ok": true, "id": id, "message": "已更新该 MCP 服务器并同步到各应用" }))
}

fn tool_set_apps(state: &AppState, args: &Value) -> Result<Value, String> {
    let id = required_str(args, "id")?;
    if is_preset_id(&id) {
        return Err(PRESET_LOCKED.to_string());
    }
    let value = args
        .get("apps")
        .ok_or_else(|| "缺少 apps 字段（例如 {\"claude\": true}）".to_string())?;
    let mut server = load_one(state, &id)?;
    apply_apps_patch(&mut server.apps, value)?;
    McpService::upsert_server(state, server).map_err(|err| err.to_string())?;

    let server = load_one(state, &id)?;
    Ok(json!({
        "ok": true,
        "id": id,
        "enabledApps": enabled_app_ids(&server.apps),
    }))
}

fn tool_delete(state: &AppState, args: &Value) -> Result<Value, String> {
    let id = required_str(args, "id")?;
    if is_preset_id(&id) {
        return Err(PRESET_LOCKED.to_string());
    }
    let deleted = McpService::delete_server(state, &id).map_err(|err| err.to_string())?;
    if !deleted {
        return Err(format!("MCP 服务器 '{id}' 不存在"));
    }
    Ok(json!({ "ok": true, "id": id, "deleted": true }))
}

fn tool_sync(state: &AppState, args: &Value) -> Result<Value, String> {
    let apps = args.get("apps").and_then(Value::as_array).map(|items| {
        items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect::<Vec<_>>()
    });

    let targets = McpService::resync_targets(apps.as_deref()).map_err(|err| err.to_string())?;
    let outcomes: Vec<Value> = targets
        .iter()
        .map(|app| {
            let outcome = McpService::resync_app(state, app);
            json!({ "app": outcome.app, "ok": outcome.ok, "error": outcome.error })
        })
        .collect();

    let failed: Vec<&Value> = outcomes
        .iter()
        .filter(|item| item.get("ok").and_then(Value::as_bool) != Some(true))
        .collect();
    let mut payload = json!({ "ok": failed.is_empty(), "results": outcomes });
    if !failed.is_empty() {
        if let Some(obj) = payload.as_object_mut() {
            obj.insert(
                "message".to_string(),
                json!("部分应用同步失败，详见 results"),
            );
        }
    }
    Ok(payload)
}

fn app_catalog() -> Value {
    let apps: Vec<Value> = managed_apps()
        .into_iter()
        .map(|app| {
            json!({
                "id": app.as_str(),
                "label": app.as_str(),
                "managed": true,
            })
        })
        .collect();
    json!({
        "apps": apps,
        "presetId": PRESET_MCP_ID,
        "note": "apps 只支持上述应用；claude-desktop 与 openclaw 暂不支持由 CC Switch 管理 MCP",
    })
}

// ============================================================================
// 数据读取与转换
// ============================================================================

fn load_all(state: &AppState) -> Result<indexmap::IndexMap<String, McpServer>, String> {
    state
        .db
        .get_all_mcp_servers()
        .map_err(|err| err.to_string())
}

fn load_one(state: &AppState, id: &str) -> Result<McpServer, String> {
    load_all(state)?
        .get(id)
        .cloned()
        .ok_or_else(|| format!("MCP 服务器 '{id}' 不存在"))
}

fn summary(server: &McpServer) -> Value {
    let spec = &server.server;
    let transport = spec.get("type").and_then(Value::as_str).unwrap_or("stdio");

    json!({
        "id": server.id,
        "name": server.name,
        "isPreset": is_preset_id(&server.id),
        "transport": transport,
        "command": spec.get("command").cloned().unwrap_or(Value::Null),
        "args": spec.get("args").cloned().unwrap_or(Value::Null),
        "url": spec.get("url").cloned().unwrap_or(Value::Null),
        "apps": server.apps,
        "enabledApps": enabled_app_ids(&server.apps),
        "description": server.description,
        "tags": server.tags,
    })
}

fn enabled_app_ids(apps: &McpApps) -> Vec<&'static str> {
    managed_apps()
        .into_iter()
        .filter(|app| apps.is_enabled_for(app))
        .map(|app| app.as_str_static())
        .collect()
}

/// 把 {"claude": true, ...} 或 ["claude", "codex"] 合并进 apps
fn apply_apps_patch(apps: &mut McpApps, value: &Value) -> Result<(), String> {
    if let Some(obj) = value.as_object() {
        for (key, enabled) in obj {
            let app = AppType::from_str(key).map_err(|err| err.to_string())?;
            ensure_managed(&app)?;
            let enabled = enabled
                .as_bool()
                .ok_or_else(|| format!("apps.{key} 必须是布尔值"))?;
            apps.set_enabled_for(&app, enabled);
        }
        return Ok(());
    }

    if let Some(items) = value.as_array() {
        for app in managed_apps() {
            apps.set_enabled_for(&app, false);
        }
        for item in items {
            let raw = item
                .as_str()
                .ok_or_else(|| "apps 数组元素必须是字符串".to_string())?;
            let app = AppType::from_str(raw).map_err(|err| err.to_string())?;
            ensure_managed(&app)?;
            apps.set_enabled_for(&app, true);
        }
        return Ok(());
    }

    Err("apps 必须是对象或字符串数组".to_string())
}

fn tags_arg(args: &Value) -> Result<Vec<String>, String> {
    match args.get("tags") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| "tags 元素必须是字符串".to_string())
            })
            .collect(),
        Some(_) => Err("tags 必须是字符串数组".to_string()),
    }
}

fn required_str(args: &Value, key: &str) -> Result<String, String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| format!("缺少必填参数 {key}"))
}

fn managed_apps() -> Vec<AppType> {
    AppType::all()
        .filter(|app| !matches!(app, AppType::ClaudeDesktop | AppType::OpenClaw))
        .collect()
}

fn ensure_managed(app: &AppType) -> Result<(), String> {
    if matches!(app, AppType::ClaudeDesktop | AppType::OpenClaw) {
        Err(format!("{} 暂不支持由 CC Switch 管理 MCP", app.as_str()))
    } else {
        Ok(())
    }
}

/// 小工具：让 AppType 的 id 在需要 'static 生命周期的场景里也能用
trait AppIdStatic {
    fn as_str_static(&self) -> &'static str;
}

impl AppIdStatic for AppType {
    fn as_str_static(&self) -> &'static str {
        match self {
            AppType::Claude => "claude",
            AppType::ClaudeDesktop => "claude-desktop",
            AppType::Codex => "codex",
            AppType::Gemini => "gemini",
            AppType::GrokBuild => "grokbuild",
            AppType::OpenCode => "opencode",
            AppType::OpenClaw => "openclaw",
            AppType::Hermes => "hermes",
            AppType::Pi => "pi",
            AppType::Dsh => "dsh",
            AppType::Kimi => "kimi",
            AppType::WorkBuddy => "workbuddy",
            AppType::Codebuddy => "codebuddy",
            AppType::ZCode => "zcode",
            AppType::Qoder => "qoder",
            AppType::Agy => "agy",
            AppType::Copilot => "copilot",
            AppType::Omp => "omp",
            AppType::Mcode => "mcode",
            AppType::TraeCn => "trae-cn",
        }
    }
}

struct RpcError {
    code: i64,
    message: String,
}

impl RpcError {
    fn method_not_found(method: &str) -> Self {
        Self {
            code: -32601,
            message: format!("不支持的方法: {method}"),
        }
    }
}

// ============================================================================
// 工具定义（tools/list）
// ============================================================================

fn tool_definitions() -> Vec<Value> {
    let mut tools = vec![
        json!({
            "name": "ccs_mcp_list",
            "title": "列出 CC Switch 中的所有 MCP 服务器",
            "description": "返回 CC Switch 管理的全部 MCP 服务器（含内置预设），包含启用的应用列表。",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        }),
        json!({
            "name": "ccs_mcp_get",
            "title": "查看单个 MCP 服务器",
            "description": "按 id 返回某个 MCP 服务器的完整配置（含原始 spec）。",
            "inputSchema": {
                "type": "object",
                "properties": { "id": { "type": "string", "description": "MCP 服务器 id" } },
                "required": ["id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "ccs_mcp_add",
            "title": "新增 MCP 服务器",
            "description": "在 CC Switch 中新增一个 MCP 服务器，并同步到指定应用（未指定 apps 时默认全部开启，未安装的应用会自动跳过）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "唯一 id，建议 kebab-case" },
                    "name": { "type": "string", "description": "显示名称" },
                    "server": {
                        "type": "object",
                        "description": "MCP 连接定义：stdio 用 {\"type\":\"stdio\",\"command\":\"...\",\"args\":[...],\"env\":{...}}；远程用 {\"type\":\"http\"|\"sse\",\"url\":\"...\"}"
                    },
                    "apps": apps_schema(),
                    "description": { "type": "string" },
                    "homepage": { "type": "string" },
                    "docs": { "type": "string" },
                    "tags": { "type": "array", "items": { "type": "string" } }
                },
                "required": ["id", "server"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "ccs_mcp_update",
            "title": "修改 MCP 服务器",
            "description": "按 id 局部修改 MCP 服务器：只覆盖传入的字段，apps 为合并语义（未提及的应用保持原状）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "name": { "type": "string" },
                    "server": { "type": "object", "description": "新的 MCP 连接定义（整体替换）" },
                    "apps": apps_schema(),
                    "description": { "type": ["string", "null"] },
                    "homepage": { "type": ["string", "null"] },
                    "docs": { "type": ["string", "null"] },
                    "tags": { "type": "array", "items": { "type": "string" } }
                },
                "required": ["id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "ccs_mcp_set_apps",
            "title": "设置 MCP 的启用应用",
            "description": "显式设置某个 MCP 在哪些应用启用；传对象时按键合并，传数组时等价于「只在这些应用启用」。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "apps": apps_schema()
                },
                "required": ["id", "apps"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "ccs_mcp_delete",
            "title": "删除 MCP 服务器",
            "description": "按 id 删除 MCP 服务器，并同时清理各应用 live 配置里的对应条目。",
            "inputSchema": {
                "type": "object",
                "properties": { "id": { "type": "string" } },
                "required": ["id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "ccs_mcp_sync",
            "title": "重新同步 MCP 到应用",
            "description": "把数据库里已启用的 MCP 重新投影到各应用的 live 配置；可用 apps 限定目标应用。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "apps": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "目标应用 id 列表，省略表示全部"
                    }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "ccs_mcp_apps",
            "title": "列出可管理的应用",
            "description": "返回 CC Switch 可以写入 MCP 配置的应用 id 列表。",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        }),
    ];
    // Skill 工具族由 skill_control 提供，与 ccs_mcp_* 并列暴露
    tools.extend(crate::skill_control::tool_defs());
    tools
}

fn apps_schema() -> Value {
    let mut properties = Map::new();
    for app in managed_apps() {
        properties.insert(app.as_str().to_string(), json!({ "type": "boolean" }));
    }
    json!({
        "type": "object",
        "description": "各应用是否启用，例如 {\"claude\": true, \"codex\": false}",
        "properties": properties,
        "additionalProperties": false
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use tempfile::TempDir;

    /// 把 HOME/USERPROFILE 指向临时目录，避免测试触碰真实 agent 配置
    struct TestHome {
        dir: TempDir,
        saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
    }

    impl TestHome {
        fn new() -> Self {
            let dir = TempDir::new().expect("temp home");
            let mut saved = Vec::new();
            for key in ["HOME", "USERPROFILE", "CC_SWITCH_TEST_HOME"] {
                saved.push((key, env::var_os(key)));
                env::set_var(key, dir.path());
            }
            Self { dir, saved }
        }
    }

    impl Drop for TestHome {
        fn drop(&mut self) {
            for (key, value) in &self.saved {
                match value {
                    Some(value) => env::set_var(key, value),
                    None => env::remove_var(key),
                }
            }
            let _ = self.dir.path();
        }
    }

    fn test_state() -> AppState {
        AppState::new(Arc::new(Database::memory().expect("memory db")))
    }

    fn call(state: &AppState, id: i64, method: &str, params: Value) -> Value {
        let message = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        handle_message(state, &message).expect("response")
    }

    fn call_tool(state: &AppState, name: &str, arguments: Value) -> Value {
        let response = call(
            state,
            1,
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
        );
        response.get("result").cloned().expect("tool result")
    }

    fn text_of(result: &Value) -> String {
        result
            .get("content")
            .and_then(Value::as_array)
            .and_then(|items| items.first())
            .and_then(|item| item.get("text"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    #[test]
    fn initialize_echoes_protocol_and_reports_server_info() {
        let state = test_state();
        let response = call(
            &state,
            7,
            "initialize",
            json!({ "protocolVersion": "2025-06-18" }),
        );
        let result = response.get("result").expect("result");
        assert_eq!(
            result.get("protocolVersion").and_then(Value::as_str),
            Some("2025-06-18")
        );
        assert_eq!(
            result.pointer("/serverInfo/name").and_then(Value::as_str),
            Some("ccs-mcp-manager")
        );
        assert!(result.pointer("/capabilities/tools").is_some());
    }

    #[test]
    fn notifications_get_no_response() {
        let state = test_state();
        let message = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        assert!(handle_message(&state, &message).is_none());
    }

    #[test]
    fn tools_list_exposes_manager_tools() {
        let state = test_state();
        let response = call(&state, 1, "tools/list", json!({}));
        let names: Vec<String> = response
            .pointer("/result/tools")
            .and_then(Value::as_array)
            .expect("tools")
            .iter()
            .filter_map(|tool| tool.get("name").and_then(Value::as_str).map(str::to_string))
            .collect();
        for expected in [
            "ccs_mcp_list",
            "ccs_mcp_get",
            "ccs_mcp_add",
            "ccs_mcp_update",
            "ccs_mcp_set_apps",
            "ccs_mcp_delete",
            "ccs_mcp_sync",
            "ccs_mcp_apps",
        ] {
            assert!(
                names.iter().any(|name| name == expected),
                "缺少工具 {expected}"
            );
        }
    }

    #[test]
    fn preset_server_is_protected() {
        let state = test_state();
        for tool in ["ccs_mcp_delete", "ccs_mcp_update"] {
            let result = call_tool(&state, tool, json!({ "id": PRESET_MCP_ID }));
            assert_eq!(result.get("isError").and_then(Value::as_bool), Some(true));
            assert!(
                text_of(&result).contains("预设"),
                "{tool} 应返回预设保护提示"
            );
        }
    }

    #[test]
    #[serial_test::serial]
    fn add_update_and_delete_roundtrip() {
        let _home = TestHome::new();
        let state = test_state();

        let added = call_tool(
            &state,
            "ccs_mcp_add",
            json!({
                "id": "demo-mcp",
                "name": "Demo MCP",
                "server": { "type": "stdio", "command": "echo", "args": ["hi"] },
                "apps": { "claude": true, "trae-cn": false }
            }),
        );
        assert_ne!(
            added.get("isError").and_then(Value::as_bool),
            Some(true),
            "{}",
            text_of(&added)
        );

        let list = call_tool(&state, "ccs_mcp_list", json!({}));
        let listed: Value = serde_json::from_str(&text_of(&list)).expect("list json");
        assert_eq!(listed.get("total").and_then(Value::as_u64), Some(1));

        let updated = call_tool(
            &state,
            "ccs_mcp_update",
            json!({ "id": "demo-mcp", "name": "Demo MCP (renamed)" }),
        );
        assert_ne!(
            updated.get("isError").and_then(Value::as_bool),
            Some(true),
            "{}",
            text_of(&updated)
        );

        let got = call_tool(&state, "ccs_mcp_get", json!({ "id": "demo-mcp" }));
        let detail: Value = serde_json::from_str(&text_of(&got)).expect("get json");
        assert_eq!(
            detail.get("name").and_then(Value::as_str),
            Some("Demo MCP (renamed)")
        );
        assert_eq!(
            detail.pointer("/spec/command").and_then(Value::as_str),
            Some("echo")
        );

        let deleted = call_tool(&state, "ccs_mcp_delete", json!({ "id": "demo-mcp" }));
        assert_ne!(
            deleted.get("isError").and_then(Value::as_bool),
            Some(true),
            "{}",
            text_of(&deleted)
        );

        let list = call_tool(&state, "ccs_mcp_list", json!({}));
        let listed: Value = serde_json::from_str(&text_of(&list)).expect("list json");
        assert_eq!(listed.get("total").and_then(Value::as_u64), Some(0));
    }

    #[test]
    fn invalid_spec_is_rejected() {
        let state = test_state();
        let result = call_tool(
            &state,
            "ccs_mcp_add",
            json!({ "id": "bad", "server": { "type": "stdio" } }),
        );
        assert_eq!(result.get("isError").and_then(Value::as_bool), Some(true));
    }

    #[test]
    fn content_length_framing_roundtrip() {
        let state = test_state();
        let request = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" });
        let body = serde_json::to_vec(&request).expect("serialize");
        let input = format!(
            "Content-Length: {}\r\n\r\n{}",
            body.len(),
            String::from_utf8_lossy(&body)
        );

        let mut output = Vec::new();
        let code = serve(
            &state,
            std::io::Cursor::new(input.into_bytes()),
            &mut output,
        );
        assert_eq!(code, 0);

        let text = String::from_utf8(output).expect("utf8");
        assert!(
            text.starts_with("Content-Length: "),
            "响应应按 Content-Length 分帧"
        );
        let json_part = text.split("\r\n\r\n").nth(1).expect("body");
        let response: Value = serde_json::from_str(json_part).expect("response json");
        assert_eq!(response.get("id").and_then(Value::as_i64), Some(1));
        assert_eq!(response.get("result"), Some(&json!({})));
    }

    #[test]
    fn newline_framing_roundtrip() {
        let state = test_state();
        let input = concat!(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"resources/list\"}\n"
        );

        let mut output = Vec::new();
        let code = serve(
            &state,
            std::io::Cursor::new(input.as_bytes().to_vec()),
            &mut output,
        );
        assert_eq!(code, 0);

        let text = String::from_utf8(output).expect("utf8");
        let lines: Vec<&str> = text.lines().filter(|line| !line.is_empty()).collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[1].contains("resources"));
    }
}
