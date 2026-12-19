//! Trae CN 自定义模型管理的 Tauri 命令。

use tauri::State;

use crate::services::trae_cn::{self, ApplyReport, TraeAuthSummary, TraeCnState, TraeProvider};
use crate::store::AppState;

/// 读取页面需要的整体状态（模式、已应用模型、Trae 登录态）。
#[tauri::command]
pub async fn trae_cn_state(state: State<'_, AppState>) -> Result<TraeCnState, String> {
    trae_cn::get_state(&state.db).map_err(|error| error.to_string())
}

/// 列出所有 Trae CN 供应商。
#[tauri::command]
pub async fn trae_cn_list_providers(
    state: State<'_, AppState>,
) -> Result<Vec<TraeProvider>, String> {
    trae_cn::list_providers(&state.db).map_err(|error| error.to_string())
}

/// 新增或更新一个供应商（按 id 覆盖）。
#[tauri::command]
pub async fn trae_cn_save_provider(
    state: State<'_, AppState>,
    provider: TraeProvider,
) -> Result<TraeProvider, String> {
    trae_cn::save_provider(&state.db, &provider).map_err(|error| error.to_string())
}

/// 删除一个供应商。
#[tauri::command]
pub async fn trae_cn_delete_provider(
    state: State<'_, AppState>,
    id: String,
) -> Result<bool, String> {
    trae_cn::delete_provider(&state.db, &id).map_err(|error| error.to_string())
}

/// 切换模式与路由模式下的当前供应商。
#[tauri::command]
pub async fn trae_cn_set_mode(
    state: State<'_, AppState>,
    mode: String,
    #[allow(non_snake_case)] activeProviderId: Option<String>,
) -> Result<TraeCnState, String> {
    trae_cn::set_mode(&state.db, &mode, activeProviderId.as_deref())
        .map_err(|error| error.to_string())?;
    trae_cn::get_state(&state.db).map_err(|error| error.to_string())
}

/// 把当前配置写入 Trae（新增 / 更新 / 删除）。
#[tauri::command]
pub async fn trae_cn_apply(
    state: State<'_, AppState>,
    mode: String,
    #[allow(non_snake_case)] activeProviderId: Option<String>,
) -> Result<ApplyReport, String> {
    trae_cn::apply(
        &state.db,
        &state.proxy_service,
        &mode,
        activeProviderId.as_deref(),
    )
    .await
    .map_err(|error| error.to_string())
}

/// 从 Trae 移除 CC Switch 写进去的所有模型。
#[tauri::command]
pub async fn trae_cn_clear(state: State<'_, AppState>) -> Result<usize, String> {
    trae_cn::clear_applied(&state.db)
        .await
        .map_err(|error| error.to_string())
}

/// 探测 Trae CN 登录态（不返回 token）。
#[tauri::command]
pub async fn trae_cn_probe_auth() -> Result<TraeAuthSummary, String> {
    Ok(trae_cn::probe_auth())
}
