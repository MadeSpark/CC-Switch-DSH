//! Trae CN 自定义模型管理。
//!
//! Trae CN 的自定义模型列表保存在 Trae 云端（`add_custom_model` /
//! `update_custom_model`），本地只留一份缓存（`state.vscdb` 的
//! `AI.agent.model.model_list_map`）。因此 CC Switch 不直接改缓存，而是：
//!
//! 1. 用 Trae 自己的登录态（`storage.json` 里 `iCubeAuthInfo://icube.cloudide`
//!    的密文，按 Trae 的 byteCrypto 格式解密）拿真实 token；
//! 2. 调官方接口增删改自定义模型；
//! 3. 读本地缓存的 `custom_model_id` 做二次对账（新增接口通常不回 id）。
//!
//! 供应商复用 `providers` 表，`app_type = "trae-cn"`；模式等 UI 状态放在
//! `settings` KV 表。

use std::path::{Path, PathBuf};
use std::time::Duration;

use aes::cipher::generic_array::GenericArray;
use aes::cipher::{BlockDecrypt, KeyInit};
use aes::Aes128;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha512};

use crate::app_config::AppType;
use crate::database::Database;
use crate::error::AppError;
use crate::provider::Provider;
use crate::services::proxy::ProxyService;

/// providers / usage 日志里用的应用标识。
#[allow(dead_code)]
pub const APP_TYPE: &str = "trae-cn";
/// Trae 自定义模型支持的三种协议（和官方 UI 的「API 格式」一一对应）。
pub const API_FORMAT_OPENAI: &str = "openai";
pub const API_FORMAT_RESPONSES: &str = "responses";
pub const API_FORMAT_ANTHROPIC: &str = "anthropic";
/// Trae 官方 API 的 CN 网关。
const TRAE_API_HOST: &str = "https://trae-api-cn.mchost.guru";
/// 本地代理给 Trae 用的路径前缀（base_url 里带）。
pub const PROXY_PREFIX: &str = "/trae-cn";

const SETTING_MODE: &str = "trae_cn_mode";
const SETTING_ACTIVE_PROVIDER: &str = "trae_cn_active_provider";
const SETTING_APPLIED: &str = "trae_cn_applied";
const SETTING_LAST_APPLIED_AT: &str = "trae_cn_last_applied_at";

/// 路由模式：所有模型都走 `/trae-cn/route/v1/chat/completions`。
pub const MODE_ROUTE: &str = "route";
/// 聚合模式：一条模型一条 `/trae-cn/agg/:key/v1/chat/completions`。
pub const MODE_AGGREGATE: &str = "aggregate";

/// 历史遗留的直连模式取值。直连会把明文 API Key 写进 Trae 云端且统计不到
/// token 用量，已下线；老设置读到时统一归一到路由模式。
const LEGACY_MODE_DIRECT: &str = "direct";

/// 把外部传入的格式（含历史别名）归一到三种协议之一；空值视为 OpenAI。
pub fn normalize_api_format(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "anthropic" | "custom_anthropic_compatible" => API_FORMAT_ANTHROPIC.to_string(),
        "responses" | "response" | "custom_response_compatible" => API_FORMAT_RESPONSES.to_string(),
        _ => API_FORMAT_OPENAI.to_string(),
    }
}

/// Trae 自定义模型请求体里的 `provider` 字段。
fn model_provider(api_format: &str) -> &'static str {
    match api_format {
        API_FORMAT_ANTHROPIC => "custom_anthropic_compatible",
        API_FORMAT_RESPONSES => "custom_response_compatible",
        _ => "custom_openai_compatible",
    }
}

/// 供应商 base URL 后面要补的协议路径（和 Trae 官方 UI 一致）。
fn api_endpoint_path(api_format: &str) -> &'static str {
    match api_format {
        API_FORMAT_ANTHROPIC => "/v1/messages",
        API_FORMAT_RESPONSES => "/responses",
        _ => "/chat/completions",
    }
}

/// 没填思考参数名时，按协议给 Trae 的默认值。
fn default_reasoning_parameter(api_format: &str) -> &'static str {
    match api_format {
        API_FORMAT_ANTHROPIC => "output_config.effort",
        API_FORMAT_RESPONSES => "reasoning.effort",
        _ => "reasoning_effort",
    }
}

// ---------------------------------------------------------------------------
// 数据模型
// ---------------------------------------------------------------------------

/// 一个 Trae 自定义模型的可配置项。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TraeModel {
    /// 上游模型 ID（Trae 请求里 `model` 字段）。
    pub id: String,
    /// 在 Trae 模型选择器里显示的名字。
    #[serde(default)]
    pub name: String,
    /// 最大上下文（对应 Trae 的 `prompt_max_tokens`）。空 = 交给 Trae 默认值。
    #[serde(default)]
    pub context_window: Option<u64>,
    /// 最大输出 token（`max_tokens`）。空 = 交给 Trae 默认值。
    #[serde(default)]
    pub max_output_tokens: Option<u64>,
    /// 思考等级参数名，默认 `reasoning_effort`。
    #[serde(default)]
    pub reasoning_parameter: Option<String>,
    /// 思考等级可选项；空 = 不向 Trae 声明思考等级。
    #[serde(default)]
    pub reasoning_efforts: Vec<String>,
}

impl TraeModel {
    fn display_name(&self) -> String {
        let name = self.name.trim();
        if name.is_empty() {
            self.id.clone()
        } else {
            name.to_string()
        }
    }
}

/// 一个 Trae 供应商。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TraeProvider {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub website_url: String,
    #[serde(default)]
    pub notes: String,
    /// 图标名称（如 "openai"）；与通用供应商的 icon 列同义。
    #[serde(default)]
    pub icon: String,
    /// 图标颜色（Hex）；与通用供应商的 iconColor 列同义。
    #[serde(default)]
    pub icon_color: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub api_key: String,
    /// API 格式：openai / responses / anthropic；空值按 openai 处理。
    #[serde(default)]
    pub api_format: String,
    /// 默认模型：写入 Trae 时排在模型列表最前。空 = 保持配置顺序。
    #[serde(default)]
    pub default_model: String,
    /// 测速面板里手工加过的请求地址，下次打开还能选。
    #[serde(default)]
    pub endpoint_candidates: Vec<String>,
    #[serde(default)]
    pub models: Vec<TraeModel>,
}

/// 已经写入 Trae 的一条自定义模型记录。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AppliedModel {
    pub model_name: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub base_url: String,
    /// Trae 云端 id；新增接口不返回，靠本地缓存补。
    #[serde(default)]
    pub custom_model_id: Option<i64>,
    #[serde(default)]
    pub provider_id: Option<String>,
    /// 上次写入的配置指纹，没变化就跳过。
    #[serde(default)]
    pub signature: String,
}

/// token 概况（不含 token 本身）。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TraeAuthSummary {
    pub signed_in: bool,
    #[serde(default)]
    pub account: Option<String>,
    #[serde(default)]
    pub user_id: Option<String>,
    #[serde(default)]
    pub expires_at: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

/// 页面需要的整体状态。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TraeCnState {
    pub mode: String,
    #[serde(default)]
    pub active_provider_id: Option<String>,
    #[serde(default)]
    pub applied: Vec<AppliedModel>,
    #[serde(default)]
    pub last_applied_at: Option<i64>,
    #[serde(default)]
    pub auth: TraeAuthSummary,
}

/// 一次「应用到 Trae」的结果。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ApplyReport {
    pub mode: String,
    pub added: usize,
    pub updated: usize,
    pub deleted: usize,
    pub unchanged: usize,
    pub applied: Vec<AppliedModel>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

// ---------------------------------------------------------------------------
// byteCrypto（Trae 登录态加密格式）
// ---------------------------------------------------------------------------

const PFE: [u8; 64] = [
    82, 9, 106, 213, 48, 54, 165, 56, 191, 64, 163, 158, 129, 243, 215, 251, 124, 227, 57, 130,
    155, 47, 255, 135, 52, 142, 67, 68, 196, 222, 233, 203, 84, 123, 148, 50, 166, 194, 35, 61,
    238, 76, 149, 11, 66, 250, 195, 78, 8, 46, 161, 102, 40, 217, 36, 178, 118, 91, 162, 73, 109,
    139, 209, 37,
];
const FFE: [u8; 64] = [
    31, 221, 168, 51, 136, 7, 199, 49, 177, 18, 16, 89, 39, 128, 236, 95, 96, 81, 127, 169, 25,
    181, 74, 13, 45, 229, 122, 159, 147, 201, 156, 239, 160, 224, 59, 77, 174, 42, 245, 176, 200,
    235, 187, 60, 131, 83, 153, 97, 23, 43, 4, 126, 186, 119, 214, 38, 225, 105, 20, 99, 85, 33,
    12, 125,
];

const BLOB_HEADER_LEN: usize = 6;
const BLOB_SEED_LEN: usize = 32;
const BLOB_HASH_LEN: usize = 64;

fn sha512(data: &[u8]) -> [u8; 64] {
    let mut hasher = Sha512::new();
    hasher.update(data);
    let digest = hasher.finalize();
    let mut out = [0u8; 64];
    out.copy_from_slice(&digest);
    out
}

fn derive_key_iv(seed: &[u8]) -> ([u8; 16], [u8; 16]) {
    let mut mask = [0u8; 64];
    for (index, byte) in mask.iter_mut().enumerate() {
        *byte = PFE[index] ^ FFE[index];
    }
    let first = sha512(seed);
    let mut buffer = [0u8; 128];
    buffer[..64].copy_from_slice(&first);
    buffer[64..].copy_from_slice(&mask);
    let second = sha512(&buffer);
    let mut key = [0u8; 16];
    key.copy_from_slice(&second[..16]);
    let mut iv = [0u8; 16];
    iv.copy_from_slice(&second[16..32]);
    (key, iv)
}

/// 解密 Trae 的 `iCubeAuthInfo://icube.cloudide` 密文。
pub fn decrypt_blob(encoded: &str) -> Result<String, AppError> {
    let blob = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim().as_bytes())
        .map_err(|error| {
            AppError::InvalidInput(format!("Trae 登录态不是有效的 base64: {error}"))
        })?;
    if blob.len() < BLOB_HEADER_LEN + BLOB_SEED_LEN + 16 {
        return Err(AppError::InvalidInput("Trae 登录态长度异常".to_string()));
    }
    if blob[0] != 0x74 || blob[1] != 0x63 {
        return Err(AppError::InvalidInput("Trae 登录态格式不识别".to_string()));
    }
    let seed = &blob[BLOB_HEADER_LEN..BLOB_HEADER_LEN + BLOB_SEED_LEN];
    let (key, iv) = derive_key_iv(seed);
    let cipher = Aes128::new_from_slice(&key)
        .map_err(|_| AppError::InvalidInput("Trae 登录态密钥长度异常".to_string()))?;
    let ciphertext = &blob[BLOB_HEADER_LEN + BLOB_SEED_LEN..];
    if ciphertext.len() % 16 != 0 {
        return Err(AppError::InvalidInput(
            "Trae 登录态密文长度异常".to_string(),
        ));
    }

    let mut plain = Vec::with_capacity(ciphertext.len());
    let mut previous = iv;
    for chunk in ciphertext.chunks(16) {
        let mut block = GenericArray::clone_from_slice(chunk);
        cipher.decrypt_block(&mut block);
        for (index, byte) in block.iter().enumerate() {
            plain.push(byte ^ previous[index]);
        }
        previous.copy_from_slice(chunk);
    }

    let padding = *plain
        .last()
        .ok_or_else(|| AppError::InvalidInput("Trae 登录态解密结果为空".to_string()))?
        as usize;
    if padding == 0 || padding > 16 || padding > plain.len() {
        return Err(AppError::InvalidInput("Trae 登录态填充异常".to_string()));
    }
    plain.truncate(plain.len() - padding);

    if plain.len() <= BLOB_HASH_LEN {
        return Err(AppError::InvalidInput(
            "Trae 登录态解密结果过短".to_string(),
        ));
    }
    let expected = sha512(&plain[BLOB_HASH_LEN..]);
    if expected[..] != plain[..BLOB_HASH_LEN] {
        return Err(AppError::InvalidInput("Trae 登录态校验失败".to_string()));
    }
    String::from_utf8(plain[BLOB_HASH_LEN..].to_vec())
        .map_err(|error| AppError::InvalidInput(format!("Trae 登录态不是 UTF-8: {error}")))
}

// ---------------------------------------------------------------------------
// 登录态读取
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
struct TraeAuthPayload {
    #[serde(default)]
    token: String,
    #[serde(default, rename = "expiredAt")]
    expired_at: Option<String>,
    #[serde(default, rename = "userId")]
    user_id: Option<String>,
    #[serde(default)]
    account: Option<Value>,
}

#[derive(Debug, Clone)]
pub struct TraeAuth {
    pub token: String,
    pub expires_at: Option<String>,
    pub user_id: Option<String>,
    pub account: Option<String>,
}

fn trae_user_data_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(appdata) = std::env::var("APPDATA") {
        dirs.push(Path::new(&appdata).join("Trae CN").join("User"));
    }
    if let Ok(home) = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")) {
        dirs.push(
            Path::new(&home)
                .join(".config")
                .join("Trae CN")
                .join("User"),
        );
        dirs.push(
            Path::new(&home)
                .join("Library")
                .join("Application Support")
                .join("Trae CN")
                .join("User"),
        );
    }
    dirs
}

/// Trae CN 的 `User` 数据目录（目录尚未创建时返回平台默认路径）。
///
/// 与 [`trae_user_data_dirs`] 的区别：这里会在都不存在时给出平台惯用路径，
/// 供「配置目录 / 打开文件夹」这类只读入口使用。
pub fn user_data_dir() -> PathBuf {
    if let Some(existing) = trae_user_data_dirs().into_iter().find(|dir| dir.is_dir()) {
        return existing;
    }
    if cfg!(target_os = "windows") {
        if let Ok(appdata) = std::env::var("APPDATA") {
            return Path::new(&appdata).join("Trae CN").join("User");
        }
    }
    if cfg!(target_os = "macos") {
        if let Ok(home) = std::env::var("HOME") {
            return Path::new(&home)
                .join("Library")
                .join("Application Support")
                .join("Trae CN")
                .join("User");
        }
    }
    if let Ok(home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) {
        return Path::new(&home)
            .join(".config")
            .join("Trae CN")
            .join("User");
    }
    PathBuf::from(".").join("Trae CN").join("User")
}

fn trae_storage_json() -> Option<PathBuf> {
    trae_user_data_dirs()
        .into_iter()
        .map(|dir| dir.join("globalStorage").join("storage.json"))
        .find(|path| path.is_file())
}

fn trae_state_db() -> Option<PathBuf> {
    trae_user_data_dirs()
        .into_iter()
        .map(|dir| dir.join("globalStorage").join("state.vscdb"))
        .find(|path| path.is_file())
}

/// 读 Trae CN 的登录态并解密。
pub fn read_auth() -> Result<TraeAuth, AppError> {
    let path = trae_storage_json().ok_or_else(|| {
        AppError::Config("没找到 Trae CN 的登录信息（storage.json），请先登录 Trae CN".to_string())
    })?;
    let text = std::fs::read_to_string(&path).map_err(|error| AppError::io(&path, error))?;
    let storage: Value =
        serde_json::from_str(&text).map_err(|error| AppError::json(&path, error))?;
    let encoded = storage
        .get("iCubeAuthInfo://icube.cloudide")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| AppError::Config("Trae CN 未登录，请先在 Trae CN 里登录".to_string()))?;
    let decrypted = decrypt_blob(encoded)?;
    let payload: TraeAuthPayload = serde_json::from_str(&decrypted)
        .map_err(|error| AppError::Message(format!("Trae 登录态解析失败: {error}")))?;
    if payload.token.trim().is_empty() {
        return Err(AppError::Config("Trae CN 登录态里没有 token".to_string()));
    }
    let account = payload.account.as_ref().and_then(|account| {
        account
            .get("username")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| {
                account
                    .get("nonPlainTextMobile")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
    });
    Ok(TraeAuth {
        token: payload.token,
        expires_at: payload.expired_at,
        user_id: payload.user_id,
        account,
    })
}

/// 页面用的登录态摘要（不含 token）。
pub fn probe_auth() -> TraeAuthSummary {
    auth_summary()
}

fn auth_summary() -> TraeAuthSummary {
    match read_auth() {
        Ok(auth) => TraeAuthSummary {
            signed_in: true,
            account: auth.account,
            user_id: auth.user_id,
            expires_at: auth.expires_at,
            error: None,
        },
        Err(error) => TraeAuthSummary {
            signed_in: false,
            error: Some(error.to_string()),
            ..Default::default()
        },
    }
}

// ---------------------------------------------------------------------------
// 供应商 CRUD（providers 表，app_type = "trae-cn"）
// ---------------------------------------------------------------------------

fn normalize_provider_id(id: &str) -> Result<String, AppError> {
    let id = id.trim();
    let valid = !id.is_empty()
        && id
            .bytes()
            .next()
            .is_some_and(|first| first.is_ascii_lowercase() || first.is_ascii_digit())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
    if !valid {
        return Err(AppError::InvalidInput(
            "供应商 ID 只能包含小写字母、数字和连字符，且必须以小写字母或数字开头".to_string(),
        ));
    }
    Ok(id.to_string())
}

fn normalize_base_url(base_url: &str) -> Result<String, AppError> {
    let base_url = base_url.trim().trim_end_matches('/');
    let parsed = url::Url::parse(base_url)
        .map_err(|_| AppError::InvalidInput("Base URL 必须是有效的 http/https 地址".to_string()))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(AppError::InvalidInput(
            "Base URL 必须是有效的 http/https 地址".to_string(),
        ));
    }
    Ok(base_url.to_string())
}

fn normalize_model(model: &TraeModel) -> Result<TraeModel, AppError> {
    let id = model.id.trim();
    if id.is_empty() {
        return Err(AppError::InvalidInput("模型 ID 不能为空".to_string()));
    }
    let mut efforts: Vec<String> = Vec::new();
    for effort in &model.reasoning_efforts {
        let effort = effort.trim();
        if !effort.is_empty() && !efforts.iter().any(|existing| existing == effort) {
            efforts.push(effort.to_string());
        }
    }
    let parameter = model
        .reasoning_parameter
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    Ok(TraeModel {
        id: id.to_string(),
        name: model.name.trim().to_string(),
        context_window: model.context_window.filter(|value| *value > 0),
        max_output_tokens: model.max_output_tokens.filter(|value| *value > 0),
        reasoning_parameter: parameter,
        reasoning_efforts: efforts,
    })
}

fn normalize_provider(provider: &TraeProvider) -> Result<TraeProvider, AppError> {
    let name = provider.name.trim();
    if name.is_empty() {
        return Err(AppError::InvalidInput("供应商名称不能为空".to_string()));
    }
    let api_key = provider.api_key.trim();
    if api_key.is_empty() {
        return Err(AppError::InvalidInput("API Key 不能为空".to_string()));
    }
    let mut models: Vec<TraeModel> = Vec::new();
    for model in &provider.models {
        let model = normalize_model(model)?;
        if models.iter().any(|existing| existing.id == model.id) {
            continue;
        }
        models.push(model);
    }
    if models.is_empty() {
        return Err(AppError::InvalidInput("至少需要一个模型".to_string()));
    }
    let mut endpoint_candidates: Vec<String> = Vec::new();
    for url in &provider.endpoint_candidates {
        let url = url.trim();
        if url.starts_with("http") && !endpoint_candidates.iter().any(|existing| existing == url) {
            endpoint_candidates.push(url.to_string());
        }
    }
    Ok(TraeProvider {
        id: normalize_provider_id(&provider.id)?,
        name: name.to_string(),
        website_url: provider.website_url.trim().to_string(),
        notes: provider.notes.trim().to_string(),
        icon: provider.icon.trim().to_string(),
        icon_color: provider.icon_color.trim().to_string(),
        base_url: normalize_base_url(&provider.base_url)?,
        api_key: api_key.to_string(),
        api_format: normalize_api_format(&provider.api_format),
        default_model: provider.default_model.trim().to_string(),
        endpoint_candidates,
        models,
    })
}

fn provider_to_settings(provider: &TraeProvider) -> Value {
    json!({
        "websiteUrl": provider.website_url,
        "notes": provider.notes,
        "icon": provider.icon,
        "iconColor": provider.icon_color,
        "baseURL": provider.base_url,
        "apiKey": provider.api_key,
        "apiFormat": provider.api_format,
        "defaultModel": provider.default_model,
        "endpointCandidates": provider.endpoint_candidates,
        "models": provider.models,
    })
}

fn provider_from_settings(id: &str, name: &str, settings: &Value) -> Option<TraeProvider> {
    let base_url = settings.get("baseURL").and_then(Value::as_str)?.to_string();
    let api_key = settings
        .get("apiKey")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let api_format = normalize_api_format(
        settings
            .get("apiFormat")
            .and_then(Value::as_str)
            .unwrap_or_default(),
    );
    let website_url = settings
        .get("websiteUrl")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let notes = settings
        .get("notes")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let icon = settings
        .get("icon")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let icon_color = settings
        .get("iconColor")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let default_model = settings
        .get("defaultModel")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let endpoint_candidates: Vec<String> = settings
        .get("endpointCandidates")
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .unwrap_or_default();
    let models: Vec<TraeModel> = settings
        .get("models")
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .unwrap_or_default();
    Some(TraeProvider {
        id: id.to_string(),
        name: name.to_string(),
        website_url,
        notes,
        icon,
        icon_color,
        base_url,
        api_key,
        api_format,
        default_model,
        endpoint_candidates,
        models,
    })
}

/// 通用供应商写入路径（ProviderService）也会经过 Trae CN 的 settings_config，
/// 这里只做最小校验：至少要有合法 baseURL，字段名与 provider_to_settings 保持一致。
pub fn validate_settings(settings: &Value) -> Result<(), AppError> {
    let base_url = settings
        .get("baseURL")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    if base_url.is_empty() {
        return Err(AppError::localized(
            "provider.trae_cn.base_url.missing",
            "Trae CN 配置缺少 baseURL",
            "Trae CN configuration is missing baseURL",
        ));
    }
    normalize_base_url(&base_url).map(|_| ())
}

pub fn list_providers(db: &Database) -> Result<Vec<TraeProvider>, AppError> {
    let providers = db.get_all_providers(&AppType::TraeCn)?;
    Ok(providers
        .into_iter()
        .filter_map(|(id, provider)| {
            let mut parsed =
                provider_from_settings(&id, &provider.name, &provider.settings_config)?;
            // 早期记录只把名称存在列里，settings 里没有这两项：回退到列值。
            if parsed.website_url.is_empty() {
                parsed.website_url = provider.website_url.unwrap_or_default();
            }
            if parsed.notes.is_empty() {
                parsed.notes = provider.notes.unwrap_or_default();
            }
            if parsed.icon.is_empty() {
                parsed.icon = provider.icon.unwrap_or_default();
            }
            if parsed.icon_color.is_empty() {
                parsed.icon_color = provider.icon_color.unwrap_or_default();
            }
            Some(parsed)
        })
        .collect())
}

pub fn save_provider(db: &Database, provider: &TraeProvider) -> Result<TraeProvider, AppError> {
    let provider = normalize_provider(provider)?;
    let mut record = Provider::with_id(
        provider.id.clone(),
        provider.name.clone(),
        provider_to_settings(&provider),
        if provider.website_url.is_empty() {
            None
        } else {
            Some(provider.website_url.clone())
        },
    );
    record.notes = if provider.notes.is_empty() {
        None
    } else {
        Some(provider.notes.clone())
    };
    record.icon = if provider.icon.is_empty() {
        None
    } else {
        Some(provider.icon.clone())
    };
    record.icon_color = if provider.icon_color.is_empty() {
        None
    } else {
        Some(provider.icon_color.clone())
    };
    db.save_provider(&AppType::TraeCn, &record)?;
    Ok(provider)
}

pub fn delete_provider(db: &Database, id: &str) -> Result<bool, AppError> {
    let id = normalize_provider_id(id)?;
    db.delete_provider(&AppType::TraeCn, &id)?;
    if get_active_provider(db)?.as_deref() == Some(id.as_str()) {
        db.set_setting(SETTING_ACTIVE_PROVIDER, "")?;
    }
    Ok(true)
}

// ---------------------------------------------------------------------------
// 模式状态
// ---------------------------------------------------------------------------

fn normalize_mode(mode: &str) -> Result<String, AppError> {
    match mode.trim() {
        MODE_ROUTE => Ok(MODE_ROUTE.to_string()),
        MODE_AGGREGATE => Ok(MODE_AGGREGATE.to_string()),
        // 直连已下线（明文 Key 写进 Trae 云端必 401，且统计不到用量）：
        // 老设置 / 老前端传 "direct" 时静默迁移到路由模式。
        LEGACY_MODE_DIRECT => Ok(MODE_ROUTE.to_string()),
        other => Err(AppError::InvalidInput(format!("未知模式: {other}"))),
    }
}

pub fn get_mode(db: &Database) -> Result<String, AppError> {
    let mode = db
        .get_setting(SETTING_MODE)?
        .unwrap_or_else(|| MODE_ROUTE.to_string());
    Ok(normalize_mode(&mode).unwrap_or_else(|_| MODE_ROUTE.to_string()))
}

pub fn get_active_provider(db: &Database) -> Result<Option<String>, AppError> {
    Ok(db
        .get_setting(SETTING_ACTIVE_PROVIDER)?
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty()))
}

pub fn set_mode(
    db: &Database,
    mode: &str,
    active_provider_id: Option<&str>,
) -> Result<(), AppError> {
    let mode = normalize_mode(mode)?;
    db.set_setting(SETTING_MODE, &mode)?;
    if let Some(active) = active_provider_id {
        let active = active.trim();
        if active.is_empty() {
            db.set_setting(SETTING_ACTIVE_PROVIDER, "")?;
        } else {
            let provider_id = normalize_provider_id(active)?;
            if mode == MODE_ROUTE {
                let exists = list_providers(db)?
                    .iter()
                    .any(|provider| provider.id == provider_id);
                if !exists {
                    return Err(AppError::InvalidInput(format!(
                        "路由模式选中的供应商不存在: {provider_id}"
                    )));
                }
            }
            db.set_setting(SETTING_ACTIVE_PROVIDER, &provider_id)?;
        }
    }
    Ok(())
}

pub fn load_applied(db: &Database) -> Result<Vec<AppliedModel>, AppError> {
    let Some(raw) = db.get_setting(SETTING_APPLIED)? else {
        return Ok(Vec::new());
    };
    if raw.trim().is_empty() {
        return Ok(Vec::new());
    }
    serde_json::from_str(&raw)
        .map_err(|error| AppError::Message(format!("已应用模型记录损坏: {error}")))
}

fn store_applied(db: &Database, applied: &[AppliedModel]) -> Result<(), AppError> {
    let raw = serde_json::to_string(applied)
        .map_err(|error| AppError::Message(format!("序列化已应用记录失败: {error}")))?;
    db.set_setting(SETTING_APPLIED, &raw)
}

pub fn get_state(db: &Database) -> Result<TraeCnState, AppError> {
    Ok(TraeCnState {
        mode: get_mode(db)?,
        active_provider_id: get_active_provider(db)?,
        applied: load_applied(db)?,
        last_applied_at: db
            .get_setting(SETTING_LAST_APPLIED_AT)?
            .and_then(|value| value.parse::<i64>().ok()),
        auth: auth_summary(),
    })
}

// ---------------------------------------------------------------------------
// 路由 key（聚合模式每条模型一个稳定短 key）
// ---------------------------------------------------------------------------

fn fnv1a64(data: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in data {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// 聚合模式里 (供应商, 模型) 的稳定路由 key，直接编进 Trae 的 base_url。
pub fn route_key(provider_id: &str, model_id: &str) -> String {
    let mut seed = Vec::with_capacity(provider_id.len() + model_id.len() + 1);
    seed.extend_from_slice(provider_id.as_bytes());
    seed.push(0x1f);
    seed.extend_from_slice(model_id.as_bytes());
    format!("{:016x}", fnv1a64(&seed))
}

/// 把聚合 key 解回 (供应商, 模型)。
pub fn resolve_aggregate_route(
    db: &Database,
    key: &str,
) -> Result<Option<(TraeProvider, TraeModel)>, AppError> {
    let key = key.trim();
    if key.is_empty() {
        return Ok(None);
    }
    for provider in list_providers(db)? {
        for model in provider.models.iter() {
            if route_key(&provider.id, &model.id) == key {
                return Ok(Some((provider.clone(), model.clone())));
            }
        }
    }
    Ok(None)
}

/// 路由模式/聚合模式给 Trae 的 chat completions 地址。
pub fn proxy_chat_url(proxy_origin: &str, suffix: &str) -> String {
    format!(
        "{}{}{}",
        proxy_origin.trim_end_matches('/'),
        PROXY_PREFIX,
        suffix
    )
}

// ---------------------------------------------------------------------------
// Trae 官方接口
// ---------------------------------------------------------------------------

fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .unwrap_or_default()
}

fn config_detail(model: &TraeModel, api_format: &str) -> Value {
    let mut hyper = Map::new();
    if let Some(context) = model.context_window {
        hyper.insert("prompt_max_tokens".to_string(), json!(context));
    }
    if let Some(max_tokens) = model.max_output_tokens {
        hyper.insert("max_tokens".to_string(), json!(max_tokens));
    }
    // 1 = 开 / 2 = 关：只有声明了思考等级才把思考打开，
    // 免得给不支持思考的模型发它不认识的参数。
    let thinking = if model.reasoning_efforts.is_empty() {
        2
    } else {
        1
    };
    hyper.insert("thinking_enable".to_string(), json!(thinking));
    if !model.reasoning_efforts.is_empty() {
        let parameter = model
            .reasoning_parameter
            .clone()
            .unwrap_or_else(|| default_reasoning_parameter(api_format).to_string());
        hyper.insert(
            "reasoning_param".to_string(),
            json!({
                "parameter": parameter,
                "values": model.reasoning_efforts,
            }),
        );
    }

    json!({
        "multimodal": true,
        "model_hyper_params": Value::Object(hyper),
        "max_turn": 500,
    })
}

/// 组装 add / update 共用的请求体。
fn model_payload(
    model_name: &str,
    display_name: &str,
    api_key: &str,
    base_url: &str,
    model: &TraeModel,
    api_format: &str,
) -> Value {
    json!({
        "provider": model_provider(api_format),
        "model_name": model_name,
        "ak": api_key,
        "is_custom": true,
        "auth_type": 0,
        "sk": "",
        "region": "",
        "base_url": base_url,
        "display_name": display_name,
        "config_detail": config_detail(model, api_format),
        // Trae 官方 UI 在没有思考等级时会显式清掉旧的 reasoning_param。
        "clearReasoningParam": model.reasoning_efforts.is_empty(),
    })
}

async fn call_api(auth: &TraeAuth, path: &str, body: &Value) -> Result<(), AppError> {
    let url = format!("{TRAE_API_HOST}{path}");
    let response = http_client()
        .post(&url)
        .header("Authorization", format!("Cloud-IDE-JWT {}", auth.token))
        .header("X-User-Region", "CN")
        .header("Content-Type", "application/json")
        .header("User-Agent", "Trae CN")
        .json(body)
        .send()
        .await
        .map_err(|error| AppError::Message(format!("请求 Trae 接口失败: {error}")))?;

    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|error| AppError::Message(format!("读取 Trae 接口响应失败: {error}")))?;
    if !status.is_success() {
        return Err(AppError::Message(format!(
            "Trae 接口返回 {status}: {}",
            text.chars().take(300).collect::<String>()
        )));
    }
    let parsed: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    match parsed.get("code").and_then(Value::as_i64) {
        Some(0) | None => Ok(()),
        Some(code) => Err(AppError::Message(format!(
            "Trae 接口返回错误 {code}: {}",
            parsed
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("未知错误")
        ))),
    }
}

async fn add_custom_model(
    auth: &TraeAuth,
    model_name: &str,
    display_name: &str,
    api_key: &str,
    base_url: &str,
    model: &TraeModel,
    api_format: &str,
) -> Result<(), AppError> {
    let payload = model_payload(
        model_name,
        display_name,
        api_key,
        base_url,
        model,
        api_format,
    );
    call_api(auth, "/api/ide/v1/add_custom_model", &payload).await
}

async fn update_custom_model(
    auth: &TraeAuth,
    id: i64,
    model_name: &str,
    display_name: &str,
    api_key: &str,
    base_url: &str,
    model: &TraeModel,
    api_format: &str,
) -> Result<(), AppError> {
    let mut payload = model_payload(
        model_name,
        display_name,
        api_key,
        base_url,
        model,
        api_format,
    );
    if let Value::Object(object) = &mut payload {
        object.insert("action".to_string(), json!("update"));
        object.insert("id".to_string(), json!(id));
    }
    call_api(auth, "/api/ide/v1/update_custom_model", &payload).await
}

async fn delete_custom_model(auth: &TraeAuth, id: i64) -> Result<(), AppError> {
    call_api(
        auth,
        "/api/ide/v1/update_custom_model",
        &json!({ "action": "delete", "id": id }),
    )
    .await
}

// ---------------------------------------------------------------------------
// 本地缓存（state.vscdb）读取：拿 custom_model_id
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub(crate) struct CachedModel {
    pub custom_model_id: Option<i64>,
}

fn strip_model_prefix(name: &str) -> &str {
    name.rsplit("//").next().unwrap_or(name)
}

fn collect_cached_models(map: &Value, out: &mut std::collections::HashMap<String, CachedModel>) {
    let Some(functions) = map.as_object() else {
        return;
    };
    for models in functions.values() {
        let Some(models) = models.as_array() else {
            continue;
        };
        for model in models {
            let Some(name) = model.get("name").and_then(Value::as_str) else {
                continue;
            };
            let Some(raw_id) = model.get("custom_model_id") else {
                continue;
            };
            let id = match raw_id {
                Value::String(value) => value.trim().parse::<i64>().ok(),
                Value::Number(number) => number.as_i64(),
                _ => None,
            };
            let Some(id) = id else { continue };
            let key = strip_model_prefix(name).to_string();
            let entry = CachedModel {
                custom_model_id: Some(id),
            };
            out.insert(key, entry);
        }
    }
}

/// 读 Trae 本地模型缓存（需要连同 `-wal` / `-shm` 一起复制，否则可能读到旧数据）。
pub fn read_cached_models() -> Result<std::collections::HashMap<String, CachedModel>, AppError> {
    let Some(db_path) = trae_state_db() else {
        return Ok(std::collections::HashMap::new());
    };
    let temp_dir =
        std::env::temp_dir().join(format!("ccs-trae-cn-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&temp_dir).map_err(|error| AppError::io(&temp_dir, error))?;
    let target = temp_dir.join("state.vscdb");
    let mut copied = false;
    for suffix in ["", "-wal", "-shm"] {
        let source = PathBuf::from(format!("{}{}", db_path.display(), suffix));
        if source.is_file() {
            let destination = PathBuf::from(format!("{}{}", target.display(), suffix));
            if std::fs::copy(&source, &destination).is_ok() && suffix.is_empty() {
                copied = true;
            }
        }
    }
    if !copied {
        let _ = std::fs::remove_dir_all(&temp_dir);
        return Ok(std::collections::HashMap::new());
    }

    let mut result = std::collections::HashMap::new();
    let open = rusqlite::Connection::open_with_flags(
        &target,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    );
    if let Ok(conn) = open {
        if let Ok(mut stmt) =
            conn.prepare("SELECT key, value FROM ItemTable WHERE key LIKE '%model_list_map%'")
        {
            let rows = stmt.query_map([], |row| {
                let key: String = row.get(0)?;
                let value: String = row.get(1)?;
                Ok((key, value))
            });
            if let Ok(rows) = rows {
                for (key, value) in rows.flatten() {
                    let legacy = key.contains("_AI.agent.model.model_list_map");
                    let core = key.contains(":AI.agent.model.model_list_map");
                    if !legacy && !core {
                        continue;
                    }
                    // 两套缓存：`_`（legacy）新增后立刻更新，`:` 落盘滞后，
                    // 所以优先 legacy 的值。
                    let mut parsed_map = std::collections::HashMap::new();
                    if let Ok(parsed) = serde_json::from_str::<Value>(&value) {
                        collect_cached_models(&parsed, &mut parsed_map);
                    }
                    for (name, cached) in parsed_map {
                        if legacy || !result.contains_key(&name) {
                            result.insert(name, cached);
                        }
                    }
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(&temp_dir);
    Ok(result)
}

// ---------------------------------------------------------------------------
// 应用（同步到 Trae）
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct DesiredModel {
    model_name: String,
    display_name: String,
    base_url: String,
    api_key: String,
    api_format: String,
    provider_id: String,
    model: TraeModel,
    signature: String,
}

fn signature(
    display_name: &str,
    base_url: &str,
    api_key: &str,
    api_format: &str,
    model: &TraeModel,
) -> String {
    let payload = json!({
        "displayName": display_name,
        "baseUrl": base_url,
        "ak": api_key,
        "apiFormat": api_format,
        "model": model,
    });
    let text = payload.to_string();
    format!("{:016x}", fnv1a64(text.as_bytes()))
}

/// 历史直连模式用过的上游地址拼接（按 API 格式补齐协议路径）。直连已下线，
/// 目前只剩单测引用，留作切换到直连方案时的参照实现。
#[allow(dead_code)]
fn upstream_endpoint(base_url: &str, api_format: &str) -> String {
    let base = base_url.trim().trim_end_matches('/');
    if api_format == API_FORMAT_OPENAI {
        return crate::proxy::trae_cn::custom_chat_completions_url(base)
            .unwrap_or_else(|| base.to_string());
    }
    let path = api_endpoint_path(api_format);
    if base.ends_with(path) {
        return base.to_string();
    }
    // base URL 可能还带着旧格式的后缀（比如从 OpenAI 切到 Anthropic）。
    for other in ["/chat/completions", "/v1/messages", "/responses"] {
        if let Some(stripped) = base.strip_suffix(other) {
            return upstream_endpoint(stripped, api_format);
        }
    }
    // 用户按官方占位习惯填到 /v1 时，Anthropic 只补 /messages。
    if api_format == API_FORMAT_ANTHROPIC && (base.ends_with("/v1") || base.ends_with("/v1beta")) {
        return format!("{base}/messages");
    }
    format!("{base}{path}")
}

fn build_desired(
    mode: &str,
    providers: &[TraeProvider],
    active_provider_id: Option<&str>,
    proxy_origin: &str,
) -> Result<Vec<DesiredModel>, AppError> {
    let mut desired: Vec<DesiredModel> = Vec::new();
    let mut used_names: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut used_display: std::collections::HashSet<String> = std::collections::HashSet::new();

    let route_url = proxy_chat_url(proxy_origin, "/route/v1/chat/completions");

    let selected: Vec<&TraeProvider> = match mode {
        MODE_ROUTE => {
            let active = active_provider_id.ok_or_else(|| {
                AppError::InvalidInput("路由模式需要先选择一个供应商".to_string())
            })?;
            let provider = providers
                .iter()
                .find(|provider| provider.id == active)
                .ok_or_else(|| AppError::InvalidInput(format!("路由供应商不存在: {active}")))?;
            vec![provider]
        }
        _ => providers.iter().collect(),
    };

    for provider in selected {
        let provider_format = normalize_api_format(&provider.api_format);
        // 本机代理对外只实现 OpenAI Chat Completions：路由 / 聚合模式下
        // Trae 侧固定按 OpenAI 写，避免它去请求不存在的 /v1/messages。
        if provider_format != API_FORMAT_OPENAI {
            return Err(AppError::InvalidInput(format!(
                "路由 / 聚合模式只支持 OpenAI Chat Completions 格式的供应商；「{}」请把供应商地址换成 OpenAI 兼容接口",
                provider.name
            )));
        }
        // 本机代理只实现 OpenAI Chat Completions，上面的检查已把其余格式挡掉。
        let api_format = API_FORMAT_OPENAI.to_string();

        // 默认模型排第一：Trae 的模型选择器按写入顺序展示，这样「默认」就是第一个。
        let default_model = provider.default_model.trim();
        let mut ordered: Vec<&TraeModel> = Vec::with_capacity(provider.models.len());
        if !default_model.is_empty() {
            if let Some(first) = provider
                .models
                .iter()
                .find(|model| model.id == default_model)
            {
                ordered.push(first);
            }
        }
        ordered.extend(
            provider
                .models
                .iter()
                .filter(|model| model.id != default_model),
        );

        for model in ordered {
            let (model_name, base_url, api_key) = match mode {
                MODE_ROUTE => (
                    model.id.clone(),
                    route_url.clone(),
                    "ccs-trae-cn-local".to_string(),
                ),
                _ => (
                    format!("{}__{}", model.id, provider.id),
                    proxy_chat_url(
                        proxy_origin,
                        &format!(
                            "/agg/{}/v1/chat/completions",
                            route_key(&provider.id, &model.id)
                        ),
                    ),
                    "ccs-trae-cn-local".to_string(),
                ),
            };

            let mut display_name = if mode == MODE_AGGREGATE {
                format!("{}({})", model.display_name(), provider.name)
            } else {
                model.display_name()
            };
            if used_display.contains(&display_name) {
                display_name = format!("{}({})", display_name, provider.name);
                let mut counter = 2;
                while used_display.contains(&display_name) {
                    display_name =
                        format!("{}({})#{}", model.display_name(), provider.name, counter);
                    counter += 1;
                }
            }

            // 同名模型只能留一条，否则 Trae 会当成同一个模型互相覆盖。
            if !used_names.insert(model_name.clone()) {
                continue;
            }
            used_display.insert(display_name.clone());
            desired.push(DesiredModel {
                signature: signature(&display_name, &base_url, &api_key, &api_format, model),
                model_name,
                display_name,
                base_url,
                api_key,
                api_format: api_format.clone(),
                provider_id: provider.id.clone(),
                model: model.clone(),
            });
        }
    }

    Ok(desired)
}

/// 把当前配置同步到 Trae。
pub async fn apply(
    db: &Database,
    proxy_service: &ProxyService,
    mode: &str,
    active_provider_id: Option<&str>,
) -> Result<ApplyReport, AppError> {
    let mode = normalize_mode(mode)?;
    let providers = list_providers(db)?;
    if providers.is_empty() {
        return Err(AppError::InvalidInput("还没有配置任何供应商".to_string()));
    }

    // 所有模式都走本机代理：直连已下线，代理是唯一能统计 token 用量的通道。
    let (proxy_origin, _) = proxy_service
        .build_proxy_urls()
        .await
        .map_err(AppError::InvalidInput)?;

    let active = match mode.as_str() {
        MODE_ROUTE => Some(
            active_provider_id
                .map(str::to_string)
                .or_else(|| get_active_provider(db).ok().flatten())
                .ok_or_else(|| {
                    AppError::InvalidInput("路由模式需要先选择一个供应商".to_string())
                })?,
        ),
        _ => active_provider_id.map(str::to_string),
    };

    let desired = build_desired(&mode, &providers, active.as_deref(), &proxy_origin)?;
    if desired.is_empty() {
        return Err(AppError::InvalidInput("没有可写入的模型".to_string()));
    }

    let auth = read_auth()?;
    let previous = load_applied(db)?;
    let cache = read_cached_models().unwrap_or_default();

    let mut report = ApplyReport {
        mode: mode.clone(),
        ..Default::default()
    };
    let mut applied: Vec<AppliedModel> = Vec::with_capacity(desired.len());

    for entry in &desired {
        let previous_entry = previous
            .iter()
            .find(|applied| applied.model_name == entry.model_name);
        let cached_id = cache
            .get(&entry.model_name)
            .and_then(|cached| cached.custom_model_id)
            .or_else(|| previous_entry.and_then(|applied| applied.custom_model_id));

        if let Some(id) = cached_id {
            let unchanged = previous_entry
                .map(|applied| applied.signature == entry.signature)
                .unwrap_or(false);
            if unchanged {
                report.unchanged += 1;
            } else {
                update_custom_model(
                    &auth,
                    id,
                    &entry.model_name,
                    &entry.display_name,
                    &entry.api_key,
                    &entry.base_url,
                    &entry.model,
                    &entry.api_format,
                )
                .await
                .map_err(|error| {
                    AppError::Message(format!("更新模型 {} 失败: {error}", entry.display_name))
                })?;
                report.updated += 1;
            }
            applied.push(AppliedModel {
                model_name: entry.model_name.clone(),
                display_name: entry.display_name.clone(),
                base_url: entry.base_url.clone(),
                custom_model_id: Some(id),
                provider_id: Some(entry.provider_id.clone()),
                signature: entry.signature.clone(),
            });
            continue;
        }

        // 已经写过一次但还没拿到 id：配置没变就不重复新增。
        if let Some(previous) = previous_entry {
            if previous.signature == entry.signature {
                report.unchanged += 1;
                applied.push(AppliedModel {
                    model_name: entry.model_name.clone(),
                    display_name: entry.display_name.clone(),
                    base_url: entry.base_url.clone(),
                    custom_model_id: None,
                    provider_id: Some(entry.provider_id.clone()),
                    signature: entry.signature.clone(),
                });
                continue;
            }
            report.warnings.push(format!(
                "{} 的配置变了但还没拿到 Trae 里的 id，这次会新增一份，重启 Trae 后可在页面里清理旧模型",
                entry.display_name
            ));
        }

        add_custom_model(
            &auth,
            &entry.model_name,
            &entry.display_name,
            &entry.api_key,
            &entry.base_url,
            &entry.model,
            &entry.api_format,
        )
        .await
        .map_err(|error| {
            AppError::Message(format!("添加模型 {} 失败: {error}", entry.display_name))
        })?;
        report.added += 1;
        applied.push(AppliedModel {
            model_name: entry.model_name.clone(),
            display_name: entry.display_name.clone(),
            base_url: entry.base_url.clone(),
            custom_model_id: None,
            provider_id: Some(entry.provider_id.clone()),
            signature: entry.signature.clone(),
        });
    }

    // 清掉上一轮写入、这一轮不再需要的模型。
    let mut orphans: Vec<AppliedModel> = Vec::new();
    for stale in previous.iter() {
        if desired
            .iter()
            .any(|entry| entry.model_name == stale.model_name)
        {
            continue;
        }
        // 上一轮新增但 Trae 还没回写 id 的，先看本地缓存里有没有。
        let resolved = stale
            .custom_model_id
            .or_else(|| cache.get(&stale.model_name).and_then(|c| c.custom_model_id));
        let Some(id) = resolved else {
            // 拿不到 id 就删不掉；把这条留着，等下次 Trae 回写 id 再清。
            report.warnings.push(format!(
                "{} 在 Trae 里没拿到 id，暂时删不掉，已留在待清理列表里",
                stale.display_name
            ));
            orphans.push(stale.clone());
            continue;
        };
        match delete_custom_model(&auth, id).await {
            Ok(()) => report.deleted += 1,
            Err(error) => {
                report
                    .warnings
                    .push(format!("删除模型 {} 失败: {error}", stale.display_name));
                orphans.push(stale.clone());
            }
        }
    }
    for orphan in orphans {
        if !applied
            .iter()
            .any(|entry| entry.model_name == orphan.model_name)
        {
            applied.push(orphan);
        }
    }

    // 新增接口不回 id，等 Trae 刷新缓存再补一次。
    if applied.iter().any(|entry| entry.custom_model_id.is_none()) {
        tokio::time::sleep(Duration::from_millis(900)).await;
        if let Ok(fresh) = read_cached_models() {
            for entry in applied.iter_mut() {
                if entry.custom_model_id.is_none() {
                    entry.custom_model_id = fresh
                        .get(&entry.model_name)
                        .and_then(|cached| cached.custom_model_id);
                }
            }
        }
    }

    store_applied(db, &applied)?;
    db.set_setting(
        SETTING_LAST_APPLIED_AT,
        &chrono::Utc::now().timestamp_millis().to_string(),
    )?;
    set_mode(db, &mode, active.as_deref())?;

    report.applied = applied;
    Ok(report)
}

/// 移除 CC Switch 写进 Trae 的所有模型。
pub async fn clear_applied(db: &Database) -> Result<usize, AppError> {
    let applied = load_applied(db)?;
    if applied.is_empty() {
        return Ok(0);
    }
    let auth = read_auth()?;
    let cache = read_cached_models().unwrap_or_default();
    let mut removed = 0usize;
    let mut leftover: Vec<AppliedModel> = Vec::new();
    for entry in applied.iter() {
        // 新增后 Trae 还没回写 id 的，先在本地缓存里找一次。
        let resolved = entry
            .custom_model_id
            .or_else(|| cache.get(&entry.model_name).and_then(|c| c.custom_model_id));
        let Some(id) = resolved else {
            leftover.push(entry.clone());
            continue;
        };
        match delete_custom_model(&auth, id).await {
            Ok(()) => removed += 1,
            Err(_) => leftover.push(entry.clone()),
        }
    }
    // 删不掉的仍然记着，等 Trae 回写 id 之后再来清。
    store_applied(db, &leftover)?;
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_key_is_stable_and_distinct() {
        let first = route_key("deepseek", "deepseek-v4-pro");
        let second = route_key("deepseek", "deepseek-v4-pro");
        let third = route_key("moonshot", "deepseek-v4-pro");
        assert_eq!(first, second);
        assert_ne!(first, third);
        assert_eq!(first.len(), 16);
    }

    #[test]
    fn payload_shape_matches_trae_contract() {
        let model = TraeModel {
            id: "deepseek-v4-pro".to_string(),
            name: "DeepSeek".to_string(),
            context_window: Some(131072),
            max_output_tokens: Some(8192),
            reasoning_parameter: None,
            reasoning_efforts: vec!["low".to_string(), "high".to_string()],
        };
        let payload = model_payload(
            "deepseek-v4-pro",
            "DeepSeek(深度求索)",
            "sk-test",
            "http://127.0.0.1:8787/trae-cn/agg/abc/v1/chat/completions",
            &model,
            API_FORMAT_OPENAI,
        );
        assert_eq!(payload["provider"], "custom_openai_compatible");
        assert_eq!(payload["is_custom"], true);
        assert_eq!(payload["config_detail"]["max_turn"], 500);
        assert_eq!(
            payload["config_detail"]["model_hyper_params"]["prompt_max_tokens"],
            131072
        );
        assert_eq!(
            payload["config_detail"]["model_hyper_params"]["reasoning_param"]["parameter"],
            "reasoning_effort"
        );
    }

    #[test]
    fn payload_uses_protocol_specific_provider_and_reasoning_default() {
        let model = TraeModel {
            id: "claude-sonnet".to_string(),
            reasoning_efforts: vec!["low".to_string()],
            ..Default::default()
        };
        let anthropic = model_payload(
            "claude-sonnet",
            "Claude",
            "sk-test",
            "https://api.anthropic.com/v1/messages",
            &model,
            API_FORMAT_ANTHROPIC,
        );
        assert_eq!(anthropic["provider"], "custom_anthropic_compatible");
        assert_eq!(
            anthropic["config_detail"]["model_hyper_params"]["reasoning_param"]["parameter"],
            "output_config.effort"
        );

        let responses = model_payload(
            "gpt-5",
            "GPT-5",
            "sk-test",
            "https://api.openai.com/v1/responses",
            &model,
            API_FORMAT_RESPONSES,
        );
        assert_eq!(responses["provider"], "custom_response_compatible");
        assert_eq!(
            responses["config_detail"]["model_hyper_params"]["reasoning_param"]["parameter"],
            "reasoning.effort"
        );
    }

    #[test]
    fn upstream_endpoint_matches_api_format() {
        assert_eq!(
            upstream_endpoint("https://api.deepseek.com/v1", API_FORMAT_OPENAI),
            "https://api.deepseek.com/v1/chat/completions"
        );
        assert_eq!(
            upstream_endpoint("https://api.anthropic.com", API_FORMAT_ANTHROPIC),
            "https://api.anthropic.com/v1/messages"
        );
        assert_eq!(
            upstream_endpoint(
                "https://api.anthropic.com/v1/messages",
                API_FORMAT_ANTHROPIC
            ),
            "https://api.anthropic.com/v1/messages"
        );
        assert_eq!(
            upstream_endpoint("https://api.openai.com/v1", API_FORMAT_RESPONSES),
            "https://api.openai.com/v1/responses"
        );
        // 切换格式时替换旧后缀，而不是叠加。
        assert_eq!(
            upstream_endpoint(
                "https://api.example.com/v1/chat/completions",
                API_FORMAT_ANTHROPIC
            ),
            "https://api.example.com/v1/messages"
        );
        assert_eq!(
            upstream_endpoint("https://api.example.com/v1", API_FORMAT_ANTHROPIC),
            "https://api.example.com/v1/messages"
        );
    }

    fn provider_with_format(api_format: &str) -> TraeProvider {
        TraeProvider {
            id: "claude".to_string(),
            name: "Claude".to_string(),
            base_url: "https://api.anthropic.com".to_string(),
            api_key: "sk-ant".to_string(),
            api_format: api_format.to_string(),
            models: vec![TraeModel {
                id: "claude-sonnet-5-5".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn legacy_direct_mode_migrates_to_route() {
        assert_eq!(normalize_mode("direct").unwrap(), MODE_ROUTE);
        assert_eq!(normalize_mode(" direct ").unwrap(), MODE_ROUTE);
        assert_eq!(normalize_mode("route").unwrap(), MODE_ROUTE);
        assert_eq!(normalize_mode("aggregate").unwrap(), MODE_AGGREGATE);
        assert!(normalize_mode("nope").is_err());
    }

    #[test]
    fn route_mode_never_writes_upstream_key() {
        let desired = build_desired(
            MODE_ROUTE,
            &[provider_with_format(API_FORMAT_OPENAI)],
            Some("claude"),
            "http://127.0.0.1:8787",
        )
        .expect("route mode should build desired models");
        assert_eq!(desired.len(), 1);
        assert_eq!(
            desired[0].base_url,
            "http://127.0.0.1:8787/trae-cn/route/v1/chat/completions"
        );
        assert_eq!(desired[0].api_key, "ccs-trae-cn-local");
        assert_ne!(desired[0].api_key, "sk-ant");
    }

    #[test]
    fn route_mode_rejects_non_openai_formats() {
        let error = build_desired(
            MODE_ROUTE,
            &[provider_with_format(API_FORMAT_ANTHROPIC)],
            Some("claude"),
            "http://127.0.0.1:8787/trae-cn",
        )
        .expect_err("route mode must reject non OpenAI Chat providers");
        let message = format!("{error:?}");
        assert!(message.contains("OpenAI Chat Completions"), "{message}");
    }

    #[test]
    fn decrypt_rejects_garbage() {
        assert!(decrypt_blob("not-base64!!").is_err());
        assert!(decrypt_blob("dGMFEAAAAAAAAAAAAAAAAAAA").is_err());
    }
}
