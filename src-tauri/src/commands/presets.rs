//! MCP / Skill 资产预设命令层
//!
//! 预设 = kind + 名称 + item_ids 快照。应用预设时把快照中的条目
//! 逐个（item × app）交由既有 per-app 开关能力处理并同步到磁盘。

use crate::app_config::AppType;
use crate::database::AssetPreset;
use crate::error::AppError;
use crate::services::skill::SkillService;
use crate::services::McpService;
use crate::store::AppState;
use serde::{Deserialize, Serialize};
use std::str::FromStr;
use tauri::State;

/// 保存命令的输入；同时兼容 camelCase（itemIds）与 snake_case（item_ids）键名。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetPresetInput {
    pub id: Option<String>,
    pub kind: String,
    pub name: String,
    #[serde(alias = "item_ids")]
    pub item_ids: Vec<String>,
}

/// 应用预设的结果报告：成功条数 + 逐条失败信息。
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PresetApplyReport {
    pub applied: usize,
    pub failed: Vec<PresetApplyFailure>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PresetApplyFailure {
    pub app: String,
    pub message: String,
}

/// 获取预设列表，可按 kind（"mcp" / "skill"）过滤
#[tauri::command]
pub fn get_asset_presets(
    state: State<'_, AppState>,
    kind: Option<String>,
) -> Result<Vec<AssetPreset>, AppError> {
    state.db.get_asset_presets(kind.as_deref())
}

/// 新建或更新预设
#[tauri::command]
pub fn save_asset_preset(
    preset: AssetPresetInput,
    state: State<'_, AppState>,
) -> Result<AssetPreset, AppError> {
    if preset.kind != "mcp" && preset.kind != "skill" {
        return Err(AppError::localized(
            "preset.kind.invalid",
            "预设类型不合法",
            "Invalid preset kind",
        ));
    }

    let name = preset.name.trim().to_string();
    if name.is_empty() {
        return Err(AppError::localized(
            "preset.name.empty",
            "预设名称不能为空",
            "Preset name cannot be empty",
        ));
    }

    let id = match preset.id.as_deref() {
        Some(existing) if !existing.trim().is_empty() => existing.trim().to_string(),
        _ => uuid::Uuid::new_v4().to_string(),
    };

    // 同 kind 重名且 id 不同则拒绝；id 相同（更新自己）允许保留原名。
    let duplicate = state
        .db
        .get_asset_presets(Some(preset.kind.as_str()))?
        .into_iter()
        .any(|p| p.name == name && p.id != id);
    if duplicate {
        return Err(AppError::localized(
            "preset.name.duplicate",
            "同名预设已存在",
            "A preset with this name already exists",
        ));
    }

    let now = chrono::Utc::now().timestamp();
    // 更新已有预设时保留 created_at
    let created_at = state
        .db
        .get_asset_preset(&id)?
        .map(|existing| existing.created_at)
        .unwrap_or(now);

    let saved = AssetPreset {
        id,
        kind: preset.kind,
        name,
        item_ids: preset.item_ids,
        created_at,
        updated_at: now,
    };
    state.db.save_asset_preset(&saved)?;
    Ok(saved)
}

/// 删除预设，返回是否真的删了一行
#[tauri::command]
pub fn delete_asset_preset(id: String, state: State<'_, AppState>) -> Result<bool, AppError> {
    state.db.delete_asset_preset(&id)
}

/// 把预设应用到目标应用：逐条（item × app）调用既有开关能力。
///
/// 单条失败收进 failed 继续执行；即使全部失败也返回 Ok，由前端根据报告提示。
#[tauri::command]
pub fn apply_asset_preset(
    id: String,
    app_ids: Vec<String>,
    state: State<'_, AppState>,
) -> Result<PresetApplyReport, AppError> {
    let preset = state
        .db
        .get_asset_preset(&id)?
        .ok_or_else(|| AppError::localized("preset.not_found", "预设不存在", "Preset not found"))?;

    let mut applied: usize = 0;
    let mut failed: Vec<PresetApplyFailure> = Vec::new();

    // 先解析目标应用；单个非法 app 记失败并继续。
    let mut apps: Vec<(String, AppType)> = Vec::with_capacity(app_ids.len());
    for app_id in app_ids {
        match AppType::from_str(&app_id) {
            Ok(app) => apps.push((app_id, app)),
            Err(e) => failed.push(PresetApplyFailure {
                app: app_id,
                message: e.to_string(),
            }),
        }
    }

    match preset.kind.as_str() {
        "mcp" => {
            let servers = state.db.get_all_mcp_servers()?;
            for item_id in &preset.item_ids {
                if !servers.contains_key(item_id) {
                    failed.push(PresetApplyFailure {
                        app: "__preset__".to_string(),
                        message: format!("MCP server not found: {item_id}"),
                    });
                    continue;
                }
                for (app_id, app) in &apps {
                    match McpService::toggle_app(&state, item_id, app.clone(), true) {
                        Ok(()) => applied += 1,
                        Err(e) => failed.push(PresetApplyFailure {
                            app: app_id.clone(),
                            message: e.to_string(),
                        }),
                    }
                }
            }
        }
        "skill" => {
            for item_id in &preset.item_ids {
                if state.db.get_installed_skill(item_id)?.is_none() {
                    failed.push(PresetApplyFailure {
                        app: "__preset__".to_string(),
                        message: format!("Skill not found: {item_id}"),
                    });
                    continue;
                }
                for (app_id, app) in &apps {
                    match SkillService::toggle_app(&state.db, item_id, app, true) {
                        Ok(()) => applied += 1,
                        Err(e) => failed.push(PresetApplyFailure {
                            app: app_id.clone(),
                            message: e.to_string(),
                        }),
                    }
                }
            }
        }
        _ => {
            return Err(AppError::localized(
                "preset.kind.invalid",
                "预设类型不合法",
                "Invalid preset kind",
            ));
        }
    }

    Ok(PresetApplyReport { applied, failed })
}

// ========== 模型预设（独立文件 model-presets.json） ==========

use crate::services::selective_config::model_presets::{
    self, ModelPresetSettings as ModelPresets,
};

/// 读取模型预设（命名预设 + 通用参数模板）。
#[tauri::command]
pub fn get_model_presets() -> ModelPresets {
    model_presets::get_model_presets()
}

/// 保存模型预设，返回落盘后的结果（读回确认，避免前端状态与磁盘不一致）。
///
/// Tauri 用 Rust 参数名作为 IPC 的 JSON key；前端 `modelPresetsApi.save` 传的是
/// `{ payload }`，所以这里必须叫 `payload`（与旧版命令签名一致，不能改成 `presets`）。
#[tauri::command]
pub fn save_model_presets(payload: ModelPresets) -> Result<ModelPresets, String> {
    model_presets::save_model_presets(payload).map_err(|e| e.to_string())
}
