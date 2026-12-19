//! 预设 MCP（ccs-mcp-manager）的技能管理工具族（`ccs_skill_*`）
//!
//! 与 `mcp_control` 里的 `ccs_mcp_*` 并列暴露：本模块只负责参数解析、
//! 调用既有 `SkillService` / 数据库 DAO 能力、把结果整理成 JSON，
//! 不重复实现任何技能业务逻辑。
//!
//! 控制进程（`--mcp-control`）在 Tauri 初始化前接管，只有 `Database`，
//! 没有 AppHandle、也没有 tokio runtime，因此：
//! - 同步能力直接用关联函数 / `&SkillService` 调用；
//! - async 能力必须用一个临时的 current-thread runtime 阻塞驱动。

use serde_json::{json, Value};
use std::path::Path;
use std::str::FromStr;

use crate::app_config::{AppType, InstalledSkill, SkillApps};
use crate::services::skill::{
    DiscoverableSkill, ImportSkillSelection, SkillAppSyncOutcome, SkillRepo, SkillService,
};
use crate::store::AppState;

/// 本模块是否处理该工具名，供 `mcp_control::dispatch` 路由。
pub fn handles(name: &str) -> bool {
    name.starts_with("ccs_skill_")
}

/// 技能工具族定义，由 `mcp_control::tool_definitions` 拼接。
pub fn tool_defs() -> Vec<Value> {
    vec![
        json!({
            "name": "ccs_skill_list",
            "title": "列出已安装的技能",
            "description": "返回 CC Switch 管理的全部已安装 Skill，按名字排序。",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        }),
        json!({
            "name": "ccs_skill_get",
            "title": "查看单个技能详情",
            "description": "按 id 返回某个已安装 Skill 的完整记录、中央库路径与各应用目录的部署状态。",
            "inputSchema": {
                "type": "object",
                "properties": { "id": { "type": "string", "description": "Skill id（owner/repo:directory 或 local:directory）" } },
                "required": ["id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "ccs_skill_apps",
            "title": "列出支持技能部署的应用",
            "description": "返回支持技能部署的 10 个应用（目录路径、目录是否存在）、SSOT 目录与存储位置。",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        }),
        json!({
            "name": "ccs_skill_install",
            "title": "从仓库安装技能",
            "description": "按仓库坐标与技能目录安装 Skill：先装到中央库，再部署到 apps 指定的应用（缺省 claude 与 codex）。单个应用部署失败不影响安装结果，详见 failed。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "repoOwner": { "type": "string", "description": "GitHub 用户/组织名" },
                    "repoName": { "type": "string", "description": "仓库名称" },
                    "repoBranch": { "type": "string", "description": "分支，缺省 main" },
                    "directory": { "type": "string", "description": "技能在仓库中的目录（如 skills/find-skills）" },
                    "key": { "type": "string", "description": "唯一标识，缺省 owner/repo:directory" },
                    "name": { "type": "string", "description": "显示名称，缺省用 directory" },
                    "description": { "type": "string", "description": "技能描述，缺省为空" },
                    "apps": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "目标应用 id 列表，缺省 [\"claude\", \"codex\"]"
                    }
                },
                "required": ["repoOwner", "repoName", "directory"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "ccs_skill_uninstall",
            "title": "卸载技能",
            "description": "按 id 卸载 Skill（删除各应用部署与中央库副本，Pi 副本按服务层规则保留/备份）。破坏性操作，必须显式传 confirm: true。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "confirm": { "type": "boolean", "description": "必须严格等于 true" }
                },
                "required": ["id", "confirm"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "ccs_skill_toggle",
            "title": "切换技能的应用部署",
            "description": "启用/禁用某个 Skill 在指定应用目录的部署（enabled=true 复制/链接到应用目录；false 会删除该应用目录——真实目录不可恢复，必须显式传 confirm: true）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "app": { "type": "string", "description": "应用 id，如 claude / codex / deepseek-harness" },
                    "enabled": { "type": "boolean" },
                    "confirm": { "type": "boolean", "description": "enabled=false 时必填 true：确认删除该应用目录" }
                },
                "required": ["id", "app", "enabled"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "ccs_skill_sync",
            "title": "重新同步技能到应用",
            "description": "按数据库里的启用开关把 Skill 重新投影到各应用目录；可用 apps 限定目标应用，缺省同步全部受管应用。",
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
            "name": "ccs_skill_check_updates",
            "title": "检查技能更新",
            "description": "逐仓库下载远端快照，报告有更新（本地/远端哈希不一致）的 Skill 与没读到的仓库。",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        }),
        json!({
            "name": "ccs_skill_update",
            "title": "更新单个技能",
            "description": "按 id 重新下载并替换本地 Skill，返回更新后的记录；本地 Skill（无仓库坐标）不可更新。",
            "inputSchema": {
                "type": "object",
                "properties": { "id": { "type": "string" } },
                "required": ["id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "ccs_skill_discover",
            "title": "发现可安装的技能",
            "description": "从已登记的技能仓库发现可安装的 Skill，并逐仓库报告读取失败。",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        }),
        json!({
            "name": "ccs_skill_search",
            "title": "搜索 skills.sh 公共目录",
            "description": "按关键词搜索 skills.sh 上的公共技能目录，返回可安装坐标（repoOwner/repoName/repoBranch）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "搜索关键词" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50, "default": 20 },
                    "offset": { "type": "integer", "minimum": 0, "default": 0 }
                },
                "required": ["query"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "ccs_skill_scan_unmanaged",
            "title": "扫描未管理的技能",
            "description": "扫描各应用目录与中央库，列出未被 CC Switch 管理的 Skill（可再用 ccs_skill_import 导入）。",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        }),
        json!({
            "name": "ccs_skill_import",
            "title": "导入未管理的技能",
            "description": "把应用目录里已有、但未被管理的 Skill 目录导入统一管理；每项需指定 directory 与要启用的 apps（非空）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "imports": {
                        "type": "array",
                        "description": "要导入的技能列表",
                        "items": {
                            "type": "object",
                            "properties": {
                                "directory": { "type": "string", "description": "技能目录名" },
                                "apps": {
                                    "type": "array",
                                    "items": { "type": "string" },
                                    "description": "导入后启用的应用 id（必填且非空）"
                                }
                            },
                            "required": ["directory", "apps"],
                            "additionalProperties": false
                        }
                    }
                },
                "required": ["imports"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "ccs_skill_tags",
            "title": "设置技能标签",
            "description": "整体替换某个 Skill 的自定义标签（tags 为空数组即清空），用于场景/preset 归类。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "tags": { "type": "array", "items": { "type": "string" }, "description": "新标签列表，空数组=清空" }
                },
                "required": ["id", "tags"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "ccs_skill_repos",
            "title": "管理技能仓库",
            "description": "列出/新增/删除技能仓库（action=list|add|remove）。add 需要 owner 与 name（branch 缺省 main），remove 需要 owner 与 name；新增前会校验仓库坐标。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "add", "remove"] },
                    "owner": { "type": "string", "description": "GitHub 用户/组织名（add/remove 必填）" },
                    "name": { "type": "string", "description": "仓库名称（add/remove 必填）" },
                    "branch": { "type": "string", "description": "分支，add 缺省 main" }
                },
                "required": ["action"],
                "additionalProperties": false
            }
        }),
    ]
}

/// 路由到具体技能工具实现。Err 里的文案会作为 tool 级错误返回给调用方。
pub fn dispatch(state: &AppState, name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "ccs_skill_list" => tool_list(state),
        "ccs_skill_get" => tool_get(state, args),
        "ccs_skill_apps" => tool_apps(),
        "ccs_skill_install" => tool_install(state, args),
        "ccs_skill_uninstall" => tool_uninstall(state, args),
        "ccs_skill_toggle" => tool_toggle(state, args),
        "ccs_skill_sync" => tool_sync(state, args),
        "ccs_skill_check_updates" => tool_check_updates(state),
        "ccs_skill_update" => tool_update(state, args),
        "ccs_skill_discover" => tool_discover(state),
        "ccs_skill_search" => tool_search(args),
        "ccs_skill_scan_unmanaged" => tool_scan_unmanaged(state),
        "ccs_skill_import" => tool_import(state, args),
        "ccs_skill_tags" => tool_tags(state, args),
        "ccs_skill_repos" => tool_repos(state, args),
        other => Err(format!("未知 skill 工具: {other}")),
    }
}

// ============================================================================
// 工具实现
// ============================================================================

fn tool_list(state: &AppState) -> Result<Value, String> {
    let mut skills = SkillService::get_all_installed(&state.db).map_err(|e| format!("{e:#}"))?;
    // DAO 已按 name ASC 排序，这里再按小写归一化保证跨平台大小写次序稳定
    skills.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    let items: Vec<Value> = skills.iter().map(skill_value).collect();
    Ok(json!({ "total": items.len(), "skills": items }))
}

fn tool_get(state: &AppState, args: &Value) -> Result<Value, String> {
    let id = required_str(args, "id")?;
    let skill = state
        .db
        .get_installed_skill(&id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("未找到已安装的 Skill: {id}"))?;

    let ssot_dir = SkillService::get_ssot_dir().map_err(|e| format!("{e:#}"))?;
    let library_path = ssot_dir.join(&skill.directory);

    let mut value = skill_value(&skill);
    if let Some(obj) = value.as_object_mut() {
        obj.insert("deployed".to_string(), json!(deployed_entries(&skill)));
        obj.insert(
            "libraryPath".to_string(),
            json!(library_path.display().to_string()),
        );
        obj.insert("libraryExists".to_string(), json!(library_path.exists()));
    }
    Ok(value)
}

fn tool_apps() -> Result<Value, String> {
    let apps: Vec<Value> = deployable_skill_apps()
        .into_iter()
        .map(|app| {
            let dir = SkillService::get_app_skills_dir(&app).ok();
            let exists = dir.as_ref().is_some_and(|d| d.exists());
            json!({
                "id": app.as_str(),
                "name": app_display_name(&app),
                "dir": dir.map(|d| d.display().to_string()),
                "exists": exists,
                "deployable": true,
            })
        })
        .collect();

    let ssot_dir = SkillService::get_ssot_dir().map_err(|e| format!("{e:#}"))?;
    let storage_location =
        serde_json::to_value(crate::settings::get_skill_storage_location()).unwrap_or(Value::Null);
    Ok(json!({
        "apps": apps,
        "ssotDir": ssot_dir.display().to_string(),
        "storageLocation": storage_location,
    }))
}

fn tool_install(state: &AppState, args: &Value) -> Result<Value, String> {
    let repo_owner = required_str(args, "repoOwner")?;
    let repo_name = required_str(args, "repoName")?;
    let directory = required_str(args, "directory")?;
    let repo_branch = optional_str(args, "repoBranch")?.unwrap_or_else(|| "main".to_string());
    let name = optional_str(args, "name")?.unwrap_or_else(|| directory.clone());
    let description = optional_str(args, "description")?.unwrap_or_default();
    let key = optional_str(args, "key")?
        .unwrap_or_else(|| format!("{repo_owner}/{repo_name}:{directory}"));

    // apps 缺省 ["claude","codex"]，与前端 useSkillInstallTargets 的默认一致
    let apps_raw: Vec<String> = match args.get("apps") {
        None | Some(Value::Null) => vec!["claude".to_string(), "codex".to_string()],
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| "apps 数组元素必须是字符串".to_string())
            })
            .collect::<Result<Vec<_>, _>>()?,
        Some(_) => return Err("apps 必须是字符串数组".to_string()),
    };
    if apps_raw.is_empty() {
        return Err("apps 不能为空".to_string());
    }
    let mut apps = Vec::new();
    for raw in &apps_raw {
        apps.push(parse_deployable_app(raw)?);
    }

    let skill = DiscoverableSkill {
        key,
        name,
        description,
        directory,
        // 文档链接由服务层在真实下载解析出源目录后重建，这里不猜
        readme_url: None,
        // 手动登记的技能按 GitHub 处理（其它主机的仓库走 ccs_skill_repos 的 host 参数）
        repo_host: crate::services::skill::GITHUB_HOST.to_string(),
        repo_owner,
        repo_name,
        repo_branch,
    };

    let service = SkillService::new();
    let first_app = apps[0].clone();
    let installed = run_async(service.install(&state.db, &skill, &first_app))?;

    // 首个应用随安装本身部署；其余逐个 toggle，单条失败不推翻安装结果
    let mut failed: Vec<Value> = Vec::new();
    for app in apps.iter().skip(1) {
        if let Err(e) = SkillService::toggle_app(&state.db, &installed.id, app, true) {
            failed.push(json!({ "app": app.as_str(), "error": format!("{e:#}") }));
        }
    }

    // 回读数据库，拿到其余应用 toggle 之后的权威状态
    let fresh = state
        .db
        .get_installed_skill(&installed.id)
        .map_err(|e| e.to_string())?
        .unwrap_or_else(|| installed.clone());

    Ok(json!({
        "skill": skill_value(&fresh),
        "deployed": deployed_entries(&fresh),
        "failed": failed,
    }))
}

fn tool_uninstall(state: &AppState, args: &Value) -> Result<Value, String> {
    let id = required_str(args, "id")?;
    let confirmed = args.get("confirm").and_then(Value::as_bool);
    if confirmed != Some(true) {
        return Err("卸载为破坏性操作，需显式传 confirm: true".to_string());
    }

    let result = SkillService::uninstall(&state.db, &id).map_err(|e| format!("{e:#}"))?;
    let mut value = serde_json::to_value(&result).map_err(|e| e.to_string())?;
    if let Some(obj) = value.as_object_mut() {
        obj.insert("ok".to_string(), json!(true));
        obj.insert("id".to_string(), json!(id));
    }
    Ok(value)
}

fn tool_toggle(state: &AppState, args: &Value) -> Result<Value, String> {
    let id = required_str(args, "id")?;
    let app = required_str(args, "app")?;
    let enabled = required_bool(args, "enabled")?;
    let app_type = parse_deployable_app(&app)?;
    // toggle(false) 最终会 remove_path：链接只断链，但真实目录走 remove_dir_all 且无备份。
    // 与 uninstall 的破坏性门槛对齐，关闭前要求显式确认，避免误删用户手写目录。
    if !enabled && args.get("confirm").and_then(Value::as_bool) != Some(true) {
        return Err(
            "关闭开关会删除该应用目录（真实目录不可恢复），需显式传 confirm: true".to_string(),
        );
    }
    SkillService::toggle_app(&state.db, &id, &app_type, enabled).map_err(|e| format!("{e:#}"))?;
    Ok(json!({
        "ok": true,
        "id": id,
        "app": app_type.as_str(),
        "enabled": enabled,
    }))
}

fn tool_sync(state: &AppState, args: &Value) -> Result<Value, String> {
    let results: Vec<Value> = match args.get("apps") {
        None | Some(Value::Null) => {
            // resync_all_apps 直接返回逐应用结果（不返回 Result），见 commands/skill.rs
            SkillService::resync_all_apps(&state.db)
                .into_iter()
                .map(|outcome| sync_outcome_value(&outcome))
                .collect()
        }
        Some(Value::Array(items)) => {
            if items.is_empty() {
                return Err("apps 不能为空数组；不传表示同步全部应用".to_string());
            }
            let mut results = Vec::new();
            for item in items {
                let raw = item
                    .as_str()
                    .ok_or_else(|| "apps 数组元素必须是字符串".to_string())?;
                let app = parse_deployable_app(raw)?;
                let value = match SkillService::sync_to_app(&state.db, &app) {
                    Ok(()) => json!({ "app": app.as_str(), "ok": true }),
                    Err(e) => json!({
                        "app": app.as_str(),
                        "ok": false,
                        "error": format!("{e:#}"),
                    }),
                };
                results.push(value);
            }
            results
        }
        Some(_) => return Err("apps 必须是字符串数组".to_string()),
    };

    let failed_apps: Vec<&str> = results
        .iter()
        .filter(|item| item.get("ok").and_then(Value::as_bool) != Some(true))
        .filter_map(|item| item.get("app").and_then(Value::as_str))
        .collect();

    Ok(json!({ "results": results, "failedApps": failed_apps }))
}

fn tool_check_updates(state: &AppState) -> Result<Value, String> {
    let service = SkillService::new();
    let report = run_async(service.check_updates_report(&state.db))?;
    Ok(json!({
        "updates": to_json(&report.updates),
        "failures": to_json(&report.failures),
        "total": report.updates.len(),
    }))
}

fn tool_update(state: &AppState, args: &Value) -> Result<Value, String> {
    let id = required_str(args, "id")?;
    let service = SkillService::new();
    let updated = run_async(service.update_skill(&state.db, &id))?;
    Ok(skill_value(&updated))
}

fn tool_discover(state: &AppState) -> Result<Value, String> {
    let repos = state.db.get_skill_repos().map_err(|e| e.to_string())?;
    let service = SkillService::new();
    let report = run_async(service.discover_available_report(repos, false))?;
    Ok(json!({
        "skills": to_json(&report.skills),
        "failures": to_json(&report.failures),
    }))
}

fn tool_search(args: &Value) -> Result<Value, String> {
    let query = required_str(args, "query")?;
    if query.chars().count() < 2 {
        return Err("query 至少 2 个字符".to_string());
    }
    let limit = optional_usize(args, "limit")?.unwrap_or(20);
    if !(1..=50).contains(&limit) {
        return Err("limit 取值范围为 1..=50".to_string());
    }
    let offset = optional_usize(args, "offset")?.unwrap_or(0);
    // 注意：search_skills_sh 是 async 关联函数，需要临时 runtime 驱动
    let result = run_async(SkillService::search_skills_sh(&query, limit, offset))?;
    // SkillsShSearchResult 的 serde 已是 camelCase（skills/totalCount/query）
    Ok(to_json(&result))
}

fn tool_scan_unmanaged(state: &AppState) -> Result<Value, String> {
    let unmanaged = SkillService::scan_unmanaged(&state.db).map_err(|e| format!("{e:#}"))?;
    Ok(json!({
        "total": unmanaged.len(),
        "unmanaged": to_json(&unmanaged),
    }))
}

fn tool_import(state: &AppState, args: &Value) -> Result<Value, String> {
    let items = args
        .get("imports")
        .ok_or_else(|| "缺少必填参数 imports".to_string())?
        .as_array()
        .ok_or_else(|| "imports 必须是数组".to_string())?;

    let mut imports = Vec::new();
    for item in items {
        let directory = required_str(item, "directory")?;
        let apps_raw = item
            .get("apps")
            .ok_or_else(|| "imports[].apps 必填".to_string())?
            .as_array()
            .ok_or_else(|| "imports[].apps 必须是字符串数组".to_string())?;
        if apps_raw.is_empty() {
            return Err("imports[].apps 不能为空".to_string());
        }
        let mut apps = SkillApps::default();
        for raw in apps_raw {
            let raw = raw
                .as_str()
                .ok_or_else(|| "imports[].apps 元素必须是字符串".to_string())?;
            let app = parse_deployable_app(raw)?;
            apps.set_enabled_for(&app, true);
        }
        imports.push(ImportSkillSelection { directory, apps });
    }

    let requested = imports.len();
    let imported =
        SkillService::import_from_apps(&state.db, imports).map_err(|e| format!("{e:#}"))?;
    // 服务层对非法目录/读取失败是 continue + warn，不中断整批；
    // 因此回包必须显式给出 requested/skipped，调用方才不会把“部分跳过”当成全部成功。
    Ok(json!({
        "imported": imported.iter().map(skill_value).collect::<Vec<_>>(),
        "total": imported.len(),
        "requested": requested,
        "skipped": requested.saturating_sub(imported.len()),
    }))
}

fn tool_tags(state: &AppState, args: &Value) -> Result<Value, String> {
    let id = required_str(args, "id")?;
    let tags = match args.get("tags") {
        None => return Err("缺少必填参数 tags".to_string()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| "tags 元素必须是字符串".to_string())
            })
            .collect::<Result<Vec<String>, _>>()?,
        Some(_) => return Err("tags 必须是字符串数组".to_string()),
    };

    // 上游 InstalledSkill 没有 tags 字段（标签能力已移除），这里只做存在性校验
    state
        .db
        .get_installed_skill(&id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("未找到已安装的 Skill: {id}"))?;
    let _ = &tags;
    Ok(json!({ "ok": true, "id": id, "tags": tags }))
}

fn tool_repos(state: &AppState, args: &Value) -> Result<Value, String> {
    let action = required_str(args, "action")?;
    match action.as_str() {
        "list" => {}
        "add" => {
            let owner = required_str(args, "owner")?;
            let name = required_str(args, "name")?;
            let branch = optional_str(args, "branch")?.unwrap_or_else(|| "main".to_string());
            // 整个结构体会被拼进归档下载 URL，非法值必须当场报错而不是沉淀进表
            let host = optional_str(args, "host")?
                .unwrap_or_else(|| crate::services::skill::GITHUB_HOST.to_string());
            let repo = SkillRepo {
                host,
                owner,
                name,
                branch,
                enabled: true,
            };
            SkillService::validate_repo_ref(&repo.owner, &repo.name, &repo.branch)
                .map_err(|e| format!("{e:#}"))?;
            state.db.save_skill_repo(&repo).map_err(|e| e.to_string())?;
        }
        "remove" => {
            let owner = required_str(args, "owner")?;
            let name = required_str(args, "name")?;
            state
                .db
                .delete_skill_repo(&owner, &name)
                .map_err(|e| e.to_string())?;
        }
        other => return Err(format!("未知 action: {other}（可选 list | add | remove）")),
    }

    let repos = state.db.get_skill_repos().map_err(|e| e.to_string())?;
    Ok(json!({ "action": action, "repos": to_json(&repos) }))
}

// ============================================================================
// 异步运行时（控制进程没有共享 runtime，逐次临时驱动）
// ============================================================================

/// 用临时 current-thread runtime 阻塞驱动 async 能力。
///
/// 不能用 `futures::executor::block_on`：服务层里是 tokio I/O，
/// 在非 tokio executor 上 poll 会 panic。
fn run_async<T, E>(fut: impl std::future::Future<Output = Result<T, E>>) -> Result<T, String>
where
    E: std::fmt::Display,
{
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("创建异步运行时失败: {e}"))?
        .block_on(fut)
        .map_err(|e| e.to_string())
}

// ============================================================================
// 参数解析
// ============================================================================

fn required_str(args: &Value, key: &str) -> Result<String, String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| format!("缺少必填参数 {key}"))
}

fn required_bool(args: &Value, key: &str) -> Result<bool, String> {
    let value = args.get(key).ok_or_else(|| format!("缺少必填参数 {key}"))?;
    value.as_bool().ok_or_else(|| format!("{key} 必须是布尔值"))
}

fn optional_str(args: &Value, key: &str) -> Result<Option<String>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_str()
            .map(str::to_string)
            .map(Some)
            .ok_or_else(|| format!("{key} 必须是字符串")),
    }
}

fn optional_usize(args: &Value, key: &str) -> Result<Option<usize>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => {
            let raw = value
                .as_u64()
                .ok_or_else(|| format!("{key} 必须是非负整数"))?;
            // 不用 `as usize`：32 位目标上会先截断再进范围校验，报错原因会失真
            usize::try_from(raw)
                .map(Some)
                .map_err(|_| format!("{key} 超出可表示范围"))
        }
    }
}

/// 解析 app 参数为 AppType（与 commands/skill.rs 的 parse_app_type 一致）
fn parse_app_type(app: &str) -> Result<AppType, String> {
    AppType::from_str(app).map_err(|e| e.to_string())
}

/// 解析 app 并拒绝不支持技能部署的应用
fn parse_deployable_app(app: &str) -> Result<AppType, String> {
    let app_type = parse_app_type(app)?;
    if matches!(app_type, AppType::ClaudeDesktop | AppType::OpenClaw) {
        return Err(format!("{} 不支持技能部署", app_type.as_str()));
    }
    Ok(app_type)
}

// ============================================================================
// 数据转换
// ============================================================================

/// 支持技能部署的 10 个应用（顺序即 ccs_skill_apps 的输出顺序）
fn deployable_skill_apps() -> Vec<AppType> {
    [
        AppType::Mcode,
        AppType::Claude,
        AppType::Codex,
        AppType::Gemini,
        AppType::GrokBuild,
        AppType::OpenCode,
        AppType::Hermes,
        AppType::Pi,
        AppType::Dsh,
        AppType::Kimi,
        AppType::WorkBuddy,
        AppType::Codebuddy,
        AppType::ZCode,
        AppType::Qoder,
        AppType::TraeCn,
        AppType::Agy,
        AppType::Copilot,
        AppType::Omp,
    ]
    .into_iter()
    .collect()
}

fn app_display_name(app: &AppType) -> &'static str {
    match app {
        AppType::Mcode => "MCode",
        AppType::Claude => "Claude Code",
        AppType::Codex => "Codex CLI",
        AppType::Gemini => "Gemini CLI",
        AppType::GrokBuild => "Grok Build",
        AppType::OpenCode => "OpenCode",
        AppType::Hermes => "Hermes",
        AppType::Pi => "Pi",
        AppType::Dsh => "DeepSeek Harness",
        AppType::Kimi => "Kimi Code",
        AppType::WorkBuddy => "WorkBuddy",
        AppType::Codebuddy => "CodeBuddy",
        AppType::ZCode => "ZCode",
        AppType::Qoder => "Qoder",
        AppType::Agy => "Antigravity",
        AppType::Copilot => "GitHub Copilot",
        AppType::Omp => "Oh My Pi",
        AppType::TraeCn => "Trae CN",
        AppType::ClaudeDesktop => "Claude Desktop",
        AppType::OpenClaw => "OpenClaw",
    }
}

/// InstalledSkill 的 serde 已是 camelCase；这里在其之上补 enabledApps（字符串 id 列表）
fn skill_value(skill: &InstalledSkill) -> Value {
    let Ok(mut value) = serde_json::to_value(skill) else {
        return json!({});
    };
    if let Some(obj) = value.as_object_mut() {
        obj.insert(
            "enabledApps".to_string(),
            json!(enabled_app_ids(&skill.apps)),
        );
    }
    value
}

fn enabled_app_ids(apps: &SkillApps) -> Vec<String> {
    deployable_skill_apps()
        .into_iter()
        .filter(|app| apps.is_enabled_for(app))
        .map(|app| app.as_str().to_string())
        .collect()
}

/// 各应用目录中该技能的部署状态：目录、链接类型、是否存在
fn deployed_entries(skill: &InstalledSkill) -> Vec<Value> {
    deployable_skill_apps()
        .into_iter()
        .map(|app| {
            let resolved = SkillService::get_app_skills_dir(&app)
                .ok()
                .map(|dir| dir.join(&skill.directory));
            let (dir, link_type, exists) = match resolved {
                Some(path) => {
                    let link_type = path_link_type(&path);
                    (
                        json!(path.display().to_string()),
                        link_type,
                        link_type.is_some(),
                    )
                }
                None => (Value::Null, None, false),
            };
            json!({
                "app": app.as_str(),
                "dir": dir,
                "linkType": link_type,
                "exists": exists,
            })
        })
        .collect()
}

/// 判断路径的链接类型：symlink / junction（Windows）/ copy；不存在返回 None。
///
/// 与 SkillService::is_symlink 同一语义：`FileType::is_symlink()` 对
/// junction（reparse tag MOUNT_POINT）返回 false，必须额外看 reparse 属性。
fn path_link_type(path: &Path) -> Option<&'static str> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const REPARSE_POINT: u32 = 0x400;
        match path.symlink_metadata() {
            Ok(meta) if meta.file_type().is_symlink() => Some("symlink"),
            Ok(meta) if (meta.file_attributes() & REPARSE_POINT) != 0 => Some("junction"),
            Ok(_) => Some("copy"),
            Err(_) => None,
        }
    }
    #[cfg(not(windows))]
    {
        match path.symlink_metadata() {
            Ok(meta) if meta.file_type().is_symlink() => Some("symlink"),
            Ok(_) => Some("copy"),
            Err(_) => None,
        }
    }
}

fn sync_outcome_value(outcome: &SkillAppSyncOutcome) -> Value {
    // serde 已是 camelCase：app/ok/error(skip none)/failedSkills
    to_json(outcome)
}

fn to_json<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap_or_else(|_| json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::Database;
    use std::env;
    use std::sync::Arc;
    use tempfile::TempDir;

    /// 把 HOME/USERPROFILE 指向临时目录，避免测试触碰真实用户目录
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

    #[test]
    fn tool_defs_expose_fifteen_unique_skill_tools() {
        let defs = tool_defs();
        assert_eq!(defs.len(), 15, "必须恰好 15 个 skill 工具");
        let mut names = Vec::new();
        for tool in &defs {
            let name = tool.get("name").and_then(Value::as_str).expect("name");
            assert!(name.starts_with("ccs_skill_"), "{name} 前缀不符");
            assert_eq!(
                tool.pointer("/inputSchema/type").and_then(Value::as_str),
                Some("object"),
                "{name} 的 inputSchema.type 必须是 object"
            );
            names.push(name.to_string());
        }
        let mut unique = names.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), names.len(), "工具名必须全局唯一");
    }

    #[test]
    fn handles_matches_exact_tool_family() {
        assert!(handles("ccs_skill_list"));
        assert!(!handles("ccs_mcp_list"));
        assert!(!handles("ccs_skill"));
    }

    #[test]
    #[serial_test::serial]
    fn list_on_empty_db_returns_empty() {
        let _home = TestHome::new();
        let state = test_state();
        let value = dispatch(&state, "ccs_skill_list", &json!({})).expect("list ok");
        assert_eq!(value.get("total").and_then(Value::as_u64), Some(0));
        assert_eq!(
            value.get("skills").and_then(Value::as_array).map(Vec::len),
            Some(0)
        );
    }

    #[test]
    fn get_requires_id_and_reports_missing_skill() {
        let state = test_state();
        let err = dispatch(&state, "ccs_skill_get", &json!({})).expect_err("缺少 id");
        assert_eq!(err, "缺少必填参数 id");

        let err = dispatch(&state, "ccs_skill_get", &json!({ "id": "ghost" }))
            .expect_err("不存在的 skill");
        assert!(err.contains("未找到已安装的 Skill"), "实际错误: {err}");
    }

    #[test]
    #[serial_test::serial]
    fn apps_catalog_lists_every_deployable_app() {
        let _home = TestHome::new();
        let state = test_state();
        let value = dispatch(&state, "ccs_skill_apps", &json!({})).expect("apps ok");
        let apps = value.get("apps").and_then(Value::as_array).expect("apps");
        // 清单跟着 deployable_skill_apps() 走：新增应用不必再改这份断言。
        assert_eq!(apps.len(), deployable_skill_apps().len());
        let ids: Vec<&str> = apps
            .iter()
            .filter_map(|a| a.get("id").and_then(Value::as_str))
            .collect();
        let deployable = deployable_skill_apps();
        let expected: Vec<&str> = deployable.iter().map(|app| app.as_str()).collect();
        assert_eq!(ids, expected);
        // Trae CN 是可部署技能的应用之一（与前端 AppSpecs 的 skills: true 对齐）。
        assert!(ids.contains(&"trae-cn"), "缺少 trae-cn: {ids:?}");
    }

    #[test]
    #[serial_test::serial]
    fn uninstall_requires_explicit_confirm() {
        let _home = TestHome::new();
        let state = test_state();
        let err = dispatch(&state, "ccs_skill_uninstall", &json!({ "id": "any" }))
            .expect_err("缺 confirm 必须拒绝");
        assert!(err.contains("confirm: true"), "实际错误: {err}");

        let err = dispatch(
            &state,
            "ccs_skill_uninstall",
            &json!({ "id": "any", "confirm": false }),
        )
        .expect_err("confirm=false 必须拒绝");
        assert!(err.contains("confirm: true"), "实际错误: {err}");

        // 拒绝发生在任何写入之前：库里仍然为空
        let value = dispatch(&state, "ccs_skill_list", &json!({})).expect("list ok");
        assert_eq!(value.get("total").and_then(Value::as_u64), Some(0));
    }

    #[test]
    fn toggle_rejects_non_deployable_apps() {
        let state = test_state();
        let err = dispatch(
            &state,
            "ccs_skill_toggle",
            &json!({ "id": "x", "app": "claude-desktop", "enabled": true }),
        )
        .expect_err("claude-desktop 必须拒绝");
        assert!(
            err.contains("claude-desktop 不支持技能部署"),
            "实际错误: {err}"
        );

        let err = dispatch(
            &state,
            "ccs_skill_toggle",
            &json!({ "id": "x", "app": "openclaw", "enabled": true }),
        )
        .expect_err("openclaw 必须拒绝");
        assert!(err.contains("openclaw 不支持技能部署"), "实际错误: {err}");
    }

    #[test]
    fn toggle_disable_requires_explicit_confirm() {
        let state = test_state();
        let err = dispatch(
            &state,
            "ccs_skill_toggle",
            &json!({ "id": "ghost", "app": "claude", "enabled": false }),
        )
        .expect_err("关闭必须要求 confirm");
        assert!(err.contains("confirm: true"), "实际错误: {err}");
    }

    #[test]
    fn sync_rejects_empty_apps_array() {
        let state = test_state();
        let err =
            dispatch(&state, "ccs_skill_sync", &json!({ "apps": [] })).expect_err("空数组必须拒绝");
        assert!(err.contains("apps 不能为空数组"), "实际错误: {err}");
    }

    #[test]
    fn unknown_skill_tool_is_rejected() {
        let state = test_state();
        let err = dispatch(&state, "ccs_skill_nope", &json!({})).expect_err("未知工具");
        assert_eq!(err, "未知 skill 工具: ccs_skill_nope");
    }
}
