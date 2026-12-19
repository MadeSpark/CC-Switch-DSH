//! DSH 中转接管
//!
//! 接管时把 DeepSeek Harness 每个供应商的 `baseURL` 改写成本机代理的
//! `http://127.0.0.1:<port>/dsh/<provider_id>`，退出 CC Switch 时再换回原始地址——
//! 这样关掉 CC Switch 也能直接用 DSH（不依赖本机的转发进程）。
//!
//! 原始地址记在 `<app config dir>/dsh_relay_state.json`（下称「账本」）：进程被强杀时下次
//! 启动还能照着恢复。恢复不靠「账本里的中转地址和文件里的值相等」这种字符串比对——只看
//! **当前地址是不是中转地址**（回环 + `/dsh/`），因为账本和文件迟早会不同步（端口变了、
//! 账本被清过）。用户在 DSH 里手改的直连地址不匹配，不会被覆盖。
//!
//! 三条不变式：
//! - 账本先于原生配置落盘；接管时把上一轮的条目一起带上，原始地址只增不减。
//! - 恢复成功也**不清账本**，只把 `attached` 放下来：条目继续当原始地址台账，文件以后又被
//!   写回中转地址时还能照着恢复；查不到原始地址的条目留着，下次启动/退出继续重试。
//! - 原始地址永远不能是另一个中转地址，否则退出时会把死端口写回 DSH。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, RwLock};
use std::time::Duration;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::config::{atomic_write_private, get_app_config_dir};
use crate::database::Database;
use crate::error::AppError;
use crate::proxy::http_client;
use crate::proxy::types::ProxyStatus;
use crate::services::proxy::{proxy_origin, ProxyService};
use crate::settings;

// ---------------------------------------------------------------------------
// DeepSeek Harness patch 层（本地实现）
// ---------------------------------------------------------------------------
//
// 上游 4.0.52 的 dsh_config 只面向「编辑器形态」的供应商读写，没有暴露 patch 条目的原始
// 读/写。中转只需要改写一条 baseURL，所以这里保留旧实现那套「按缩进改一条条目、其它字节
// 不动」的做法：把供应商转成编辑器形态再整体写回会重写整个节点，接管/恢复就可能顺带丢掉
// 用户自己写在节点里的字段。
//
// profile 解析与上游一致：设置里的 DSH 目录 -> DSH_HOME -> ~/.dsh。改写范围是上游维护的
// 全部 profile（web/desktop，以及已存在的 headless/acp）：上游把同一份供应商表写进每一份，
// 只改一份会让跑在另一个 profile 里的 DSH 继续连原始地址。

const OFFICIAL_ENTRY_ID: &str = "llm-deepseek";
const PI_AI_ENTRY_ID: &str = "llm-pi-ai";
const DEFAULT_MODEL_ENTRY_ID: &str = "agent-default-model";

const OFFICIAL_ENTRY_NAME: &str = "@deepseek-ai/dsh-llm-deepseek";
const PI_AI_ENTRY_NAME: &str = "@deepseek-ai/dsh-llm-pi-ai";

const INDENT_STEP: usize = 2;
const PATCH_BACKUP_SUFFIX: &str = ".ccswitch.bak";
const API_KEY_FIELD: &str = "apiKey";
const API_KEY_ENV_FIELD: &str = "apiKeyEnv";
const DEFAULT_PROFILE_NAME: &str = "default";
const DESKTOP_PROFILE_NAME: &str = "desktop";

/// DSH 里官方 DeepSeek 路线的供应商 id（llm-deepseek 条目对外的 id）。
pub const DEEPSEEK_PROVIDER_ID: &str = "deepseek-official";

/// 供应商在 patch 层里的位置：官方条目，或 llm-pi-ai 的 providers 映射。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeProviderSource {
    DeepSeek,
    PiAi,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NativeProvider {
    pub name: String,
    pub source: NativeProviderSource,
    pub config: Value,
}

/// DSH 原生状态：全部供应商 + 当前默认模型指向的供应商/模型。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NativeState {
    pub providers: IndexMap<String, NativeProvider>,
    pub current_provider: Option<String>,
    pub current_model: Option<String>,
}

/// DSH 主目录，解析顺序与 dsh_config 的 data_dir 相同：设置里的 DSH 目录 -> DSH_HOME -> ~/.dsh。
/// 测试里不看设置里的覆盖目录：单测要把 DSH_HOME 指到临时目录，不能被本机设置带跑。
fn dsh_home() -> PathBuf {
    #[cfg(not(test))]
    {
        crate::dsh_config::data_dir()
    }
    #[cfg(test)]
    {
        std::env::var_os("DSH_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| crate::config::get_home_dir().join(".dsh"))
    }
}

/// 每个 profile 的 patch 文件。
fn profile_path(name: &str) -> PathBuf {
    dsh_home().join("profiles").join(name).join("cordis.patch.yml")
}

/// 上游会写这些 profile：web/desktop 总是准备；headless/acp 只在 patch 已存在时写。
const MANAGED_PROFILES: [&str; 4] = ["web", "desktop", "headless", "acp"];
/// 供应商是从这两份里读出来展示的（web 优先）。
const DISPLAY_PROFILES: [&str; 2] = ["web", "desktop"];

/// 没有显式 profile 时用哪个：DSH_PROFILE -> 已存在的 desktop -> default -> desktop。
fn active_profile() -> String {
    if let Ok(name) = std::env::var("DSH_PROFILE") {
        let trimmed = name.trim();
        if !trimmed.is_empty()
            && trimmed != "."
            && trimmed != ".."
            && !trimmed.contains(['/', '\\'])
        {
            return trimmed.to_string();
        }
    }
    let profiles = dsh_home().join("profiles");
    if profiles.join(DESKTOP_PROFILE_NAME).is_dir() {
        return DESKTOP_PROFILE_NAME.to_string();
    }
    if profiles.join(DEFAULT_PROFILE_NAME).is_dir() {
        return DEFAULT_PROFILE_NAME.to_string();
    }
    DESKTOP_PROFILE_NAME.to_string()
}

/// 受 CC Switch 管理的全部 profile patch 文件：web/desktop，外加已存在的 headless/acp。
/// 上游把同一份供应商表写进每一份，中转也必须在每一份里改写。
fn relay_patch_paths() -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = Vec::new();
    for name in MANAGED_PROFILES {
        let path = profile_path(name);
        if DISPLAY_PROFILES.contains(&name) || path.is_file() {
            paths.push(path);
        }
    }
    paths
}

/// 权威的那份 patch 文件（与上游 config_path 一致：web 优先，其次 desktop，再次第一个存在的）。
/// 备份路径、Harness recovery 副本都按它算。
fn primary_patch_path() -> PathBuf {
    DISPLAY_PROFILES
        .iter()
        .map(|name| profile_path(name))
        .find(|path| path.is_file())
        .or_else(|| {
            relay_patch_paths()
                .into_iter()
                .find(|path| path.is_file())
        })
        .unwrap_or_else(|| profile_path(&active_profile()))
}

fn mapping_key(name: &str) -> serde_yaml::Value {
    serde_yaml::Value::String(name.to_string())
}

/// YAML 值转成 JSON 值。未知标签（!!js 表达式之类）只保留值本体：中转不解释它们。
fn yaml_to_json(value: &serde_yaml::Value) -> Result<Value, AppError> {
    Ok(match value {
        serde_yaml::Value::Null => Value::Null,
        serde_yaml::Value::Bool(flag) => Value::Bool(*flag),
        serde_yaml::Value::Number(number) => {
            if let Some(int) = number.as_i64() {
                Value::from(int)
            } else if let Some(uint) = number.as_u64() {
                Value::from(uint)
            } else {
                Value::from(number.as_f64().unwrap_or_default())
            }
        }
        serde_yaml::Value::String(text) => Value::String(text.clone()),
        serde_yaml::Value::Sequence(items) => {
            Value::Array(items.iter().map(yaml_to_json).collect::<Result<_, _>>()?)
        }
        serde_yaml::Value::Mapping(mapping) => {
            let mut object = Map::new();
            for (key, item) in mapping {
                let Some(key) = key.as_str() else {
                    return Err(AppError::Config(
                        "Patch layer mapping keys must be strings".to_string(),
                    ));
                };
                object.insert(key.to_string(), yaml_to_json(item)?);
            }
            Value::Object(object)
        }
        serde_yaml::Value::Tagged(tagged) => yaml_to_json(&tagged.value)?,
    })
}

fn read_text(path: &Path) -> Result<String, AppError> {
    std::fs::read_to_string(path).map_err(|error| AppError::io(path, error))
}

/// 解析一份 patch 文件成 id -> config。顶层必须是 YAML 数组。
fn parse_entries(path: &Path, text: &str) -> Result<IndexMap<String, Value>, AppError> {
    let mut entries = IndexMap::new();
    if text.trim().is_empty() {
        return Ok(entries);
    }
    let document: serde_yaml::Value = serde_yaml::from_str(text).map_err(|error| {
        AppError::Config(format!(
            "Parse {} as patch layer: {error}; CC Switch will not rewrite a patch file it cannot read",
            path.display()
        ))
    })?;
    let items = match document {
        serde_yaml::Value::Null => return Ok(entries),
        serde_yaml::Value::Sequence(items) => items,
        _ => {
            return Err(AppError::Config(format!(
                "{} must contain a top-level YAML array of patch entries",
                path.display()
            )))
        }
    };
    for item in items {
        let serde_yaml::Value::Mapping(map) = item else {
            continue;
        };
        let Some(id) = map
            .get(&mapping_key("id"))
            .and_then(serde_yaml::Value::as_str)
        else {
            continue;
        };
        // 加载器 patch 条目分两种：带 config 的覆盖项，和 insert 之类的指令项；只有前者有 config。
        let config = match map.get(&mapping_key("config")) {
            Some(value) => yaml_to_json(value)?,
            None => Value::Object(Map::new()),
        };
        entries.insert(id.to_string(), config);
    }
    Ok(entries)
}

fn read_entries(path: &Path) -> Result<IndexMap<String, Value>, AppError> {
    if !path.is_file() {
        return Ok(IndexMap::new());
    }
    let text = read_text(path)?;
    parse_entries(path, &text)
}

/// 读一条条目的 config 子树。文件/条目不存在都是 None。
fn read_entry_config(path: &Path, entry_id: &str) -> Result<Option<Value>, AppError> {
    Ok(read_entries(path)?.shift_remove(entry_id))
}

/// 凭据引用表：DSH_HOME/.credentials.yaml 里的 refs（旧格式直接是根映射）。
fn read_credential_references() -> IndexMap<String, String> {
    let path = dsh_home().join(".credentials.yaml");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return IndexMap::new();
    };
    let Ok(document) = serde_yaml::from_str::<serde_yaml::Value>(&text) else {
        return IndexMap::new();
    };
    let Some(root) = document.as_mapping() else {
        return IndexMap::new();
    };
    let refs = if root.contains_key(&mapping_key("version")) {
        root.get(&mapping_key("refs")).and_then(|v| v.as_mapping())
    } else {
        Some(root)
    };
    refs.into_iter()
        .flat_map(|refs| refs.iter())
        .filter_map(|(key, value)| Some((key.as_str()?.to_string(), value.as_str()?.to_string())))
        .collect()
}

/// 把 apiKeyEnv 指向的凭据解出来，塞回 apiKey（转发时兜底补认证要用）。
fn with_resolved_api_key(mut config: Value, credentials: &IndexMap<String, String>) -> Value {
    let reference = config
        .get(API_KEY_ENV_FIELD)
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    if let (Some(reference), Some(object)) = (reference, config.as_object_mut()) {
        if let Some(api_key) = credentials.get(&reference) {
            object.insert(API_KEY_FIELD.to_string(), Value::String(api_key.clone()));
        }
    }
    config
}

/// 读 DSH 原生配置。权威 profile 读不出来就报错：把「读不到」当成「供应商没了」会丢原始地址。
pub(crate) fn read_native_state() -> Result<NativeState, AppError> {
    let credentials = read_credential_references();
    let authoritative = primary_patch_path();
    let mut state = NativeState::default();
    for path in relay_patch_paths() {
        let entries = match read_entries(&path) {
            Ok(entries) => entries,
            // 权威 profile 读不出来照旧报错；其余 profile 只跳过并记日志。
            Err(error) if path != authoritative => {
                log::warn!(
                    "[DSH-Relay] 跳过无法解析的 DSH profile {}: {error}",
                    path.display()
                );
                continue;
            }
            Err(error) => return Err(error),
        };
        if let Some(Value::Object(section)) = entries.get(OFFICIAL_ENTRY_ID) {
            state
                .providers
                .entry(DEEPSEEK_PROVIDER_ID.to_string())
                .or_insert_with(|| NativeProvider {
                    name: "DeepSeek".to_string(),
                    source: NativeProviderSource::DeepSeek,
                    config: with_resolved_api_key(Value::Object(section.clone()), &credentials),
                });
        }
        if let Some(providers) = entries
            .get(PI_AI_ENTRY_ID)
            .and_then(|config| config.get("providers"))
            .and_then(Value::as_object)
        {
            for (id, config) in providers {
                let Some(config) = config.as_object() else {
                    continue;
                };
                // 同一 key 在多个 profile 里出现时，先读到的（权威 profile）胜出。
                if state.providers.contains_key(id) {
                    continue;
                }
                let config = with_resolved_api_key(Value::Object(config.clone()), &credentials);
                let name = config
                    .get("displayName")
                    .and_then(Value::as_str)
                    .filter(|value| !value.trim().is_empty())
                    .unwrap_or(id)
                    .to_string();
                state.providers.insert(
                    id.clone(),
                    NativeProvider {
                        name,
                        source: NativeProviderSource::PiAi,
                        config,
                    },
                );
            }
        }
        if state.current_provider.is_none() {
            if let Some(default_model) = entries
                .get(DEFAULT_MODEL_ENTRY_ID)
                .and_then(Value::as_object)
            {
                state.current_provider = default_model
                    .get("provider")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned);
                state.current_model = default_model
                    .get("model")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned);
            }
        }
    }
    Ok(state)
}

/// 替换一条条目的 config 子树，条目不存在就追加。其它条目/注释按字节保留。
fn write_entry_config(
    path: &Path,
    entry_id: &str,
    entry_name: &str,
    config: &Value,
) -> Result<(), AppError> {
    let text = if path.is_file() {
        read_text(path)?
    } else {
        String::new()
    };
    let updated = splice_entry_config(&text, entry_id, entry_name, config)?;
    // 拒绝写 Harness 加载器读不进去的内容。
    if !updated.trim().is_empty() {
        serde_yaml::from_str::<serde_yaml::Value>(&updated).map_err(|error| {
            AppError::Config(format!(
                "Refusing to write invalid patch layer for {}: {error}",
                path.display()
            ))
        })?;
    }
    if updated == text {
        return Ok(());
    }
    backup(path, &text);
    write_patch_text(path, &updated)
}

/// 与 crate::config::write_text_file 相同，但能扛住 Harness 正开着这个文件。
///
/// Harness 的 chokidar watcher 在 awaitWriteFinish 窗口里会占住文件，Windows 上原子替换
/// 就会失败（5/32/33/1175/1176/1177）。那是竞态不是权限问题，所以短退避重试；仍不行就
/// 退化成原地重写——读者不会和它抢，至少不会把供应商留在死端口上。
fn write_patch_text(path: &Path, text: &str) -> Result<(), AppError> {
    let mut last_error: Option<AppError> = None;
    for attempt in 0..8u64 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(20 * attempt));
        }
        match crate::config::write_text_file(path, text) {
            Ok(()) => return Ok(()),
            Err(error) if is_transient_share_violation(&error) => last_error = Some(error),
            Err(error) => return Err(error),
        }
    }
    log::warn!(
        "DeepSeek Harness: replacing {} kept failing (the Harness is probably reading it), rewriting in place: {}",
        path.display(),
        last_error
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_default()
    );
    write_in_place(path, text).map_err(|error| match &last_error {
        Some(previous) => {
            AppError::Config(format!("{previous}; in-place rewrite failed too: {error}"))
        }
        None => error,
    })
}

fn write_in_place(path: &Path, text: &str) -> Result<(), AppError> {
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(path)
        .map_err(|error| AppError::io(path, error))?;
    file.write_all(text.as_bytes())
        .and_then(|_| file.flush())
        .and_then(|_| file.sync_all())
        .map_err(|error| AppError::io(path, error))
}

fn is_transient_share_violation(error: &AppError) -> bool {
    let source = match error {
        AppError::Io { source, .. } | AppError::IoContext { source, .. } => source,
        _ => return false,
    };
    matches!(
        source.raw_os_error(),
        Some(5 | 32 | 33 | 1175 | 1176 | 1177)
    ) || source.kind() == std::io::ErrorKind::PermissionDenied
}

/// 上一次写之前的内容放在 patch.ccswitch.bak，账本丢失时从这里找原始地址。
fn backup_path(path: &Path) -> PathBuf {
    let mut backup = path.as_os_str().to_owned();
    backup.push(PATCH_BACKUP_SUFFIX);
    PathBuf::from(backup)
}

fn backup(path: &Path, previous: &str) {
    if previous.trim().is_empty() {
        return;
    }
    let backup_path = backup_path(path);
    if std::fs::write(&backup_path, previous).is_err() {
        log::warn!(
            "DeepSeek Harness: could not back up {} to {}",
            path.display(),
            backup_path.display()
        );
    }
}

// ---------------------------------------------------------------------------
// 缩进感知的文本拼接
// ---------------------------------------------------------------------------

fn indent_of(line: &str) -> Option<usize> {
    if line.trim().is_empty() {
        return None;
    }
    Some(line.len() - line.trim_start_matches(' ').len())
}

/// 解析 key: value（不带数组短横线），返回裸 key。
fn mapping_key_of(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') || trimmed.starts_with('-') {
        return None;
    }
    let colon = trimmed.find(':')?;
    let rest = &trimmed[colon + 1..];
    if !(rest.is_empty() || rest.starts_with(' ')) {
        return None;
    }
    let key = trimmed[..colon].trim();
    let key = key
        .strip_prefix('\'')
        .and_then(|value| value.strip_suffix('\''))
        .or_else(|| {
            key.strip_prefix('"')
                .and_then(|value| value.strip_suffix('"'))
        })
        .unwrap_or(key);
    Some(key)
}

/// key: 同一行上的标量值。
fn mapping_value_of(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    let colon = trimmed.find(':')?;
    let rest = trimmed[colon + 1..].trim();
    if rest.is_empty() || rest.starts_with('#') {
        None
    } else {
        Some(rest)
    }
}

fn is_entry_start(line: &str) -> bool {
    if line.starts_with(' ') || line.starts_with('\t') {
        return false;
    }
    let trimmed = line.trim_end();
    trimmed == "-" || trimmed.starts_with("- ")
}

/// 从 start 开始的条目的行范围 [start, end)。
fn entry_extent(lines: &[String], start: usize) -> (usize, usize) {
    let mut end = lines.len();
    for (index, line) in lines.iter().enumerate().skip(start + 1) {
        if is_entry_start(line) {
            end = index;
            break;
        }
    }
    (start, end)
}

/// - key: value 形式的条目头（第一个 key 写在短横线那行）。
fn dash_inline_mapping(line: &str) -> Option<(&str, &str)> {
    let rest = line.trim_start().strip_prefix('-')?;
    let rest = rest.strip_prefix(' ')?;
    let key = mapping_key_of(rest)?;
    let value = mapping_value_of(rest)?;
    Some((key, value))
}

fn find_entry(lines: &[String], entry_id: &str) -> Option<(usize, usize)> {
    let matches = |value: &str| value.trim_matches(|c| c == '\'' || c == '"') == entry_id;
    for (index, line) in lines.iter().enumerate() {
        if !is_entry_start(line) {
            continue;
        }
        let (start, end) = entry_extent(lines, index);
        let inline = dash_inline_mapping(line)
            .map(|(key, value)| key == "id" && matches(value))
            .unwrap_or(false);
        let indented = (start + 1..end).any(|cursor| {
            mapping_key_of(&lines[cursor]) == Some("id")
                && mapping_value_of(&lines[cursor])
                    .map(matches)
                    .unwrap_or(false)
        });
        if inline || indented {
            return Some((start, end));
        }
    }
    None
}

/// key_line 所属块结束的位置。
fn block_end(lines: &[String], key_line: usize, limit: usize, indent: usize) -> usize {
    let mut end = key_line + 1;
    let mut cursor = key_line + 1;
    while cursor < limit {
        match indent_of(&lines[cursor]) {
            Some(value) if value > indent => {
                end = cursor + 1;
                cursor += 1;
            }
            Some(_) => break,
            None => {
                cursor += 1;
            }
        }
    }
    while end > key_line + 1 && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    end
}

fn find_child_key(
    lines: &[String],
    range: (usize, usize),
    parent_indent: usize,
    key: &str,
) -> Option<usize> {
    (range.0..range.1).find(|&cursor| {
        indent_of(&lines[cursor]) == Some(parent_indent + INDENT_STEP)
            && mapping_key_of(&lines[cursor]) == Some(key)
    })
}

fn load_lines(text: &str) -> Vec<String> {
    text.replace('\r', "")
        .lines()
        .map(|line| line.trim_end().to_string())
        .collect()
}

fn join_lines(lines: &[String]) -> String {
    let mut output = lines.join("\n");
    if !output.ends_with('\n') {
        output.push('\n');
    }
    output
}

fn splice_entry_config(
    text: &str,
    entry_id: &str,
    entry_name: &str,
    config: &Value,
) -> Result<String, AppError> {
    let mut lines = load_lines(text);
    match find_entry(&lines, entry_id) {
        Some(range) => {
            let config_line = find_child_key(&lines, range, 0, "config");
            match config_line {
                Some(config_line) => {
                    let indent = indent_of(&lines[config_line]).unwrap_or(INDENT_STEP);
                    let end = block_end(&lines, config_line, range.1, indent);
                    let mut block = vec![format!("{}config:", " ".repeat(indent))];
                    emit_yaml(config, indent + INDENT_STEP, &mut block)?;
                    if value_is_empty_container(config) {
                        block.truncate(1);
                        block[0].push_str(" {}");
                    }
                    lines.splice(config_line..end.max(config_line + 1), block);
                }
                None => {
                    let mut block = vec![format!("{}config:", " ".repeat(INDENT_STEP))];
                    emit_yaml(config, INDENT_STEP * 2, &mut block)?;
                    if value_is_empty_container(config) {
                        block.truncate(1);
                        block[0].push_str(" {}");
                    }
                    // 插在条目最后一行非空行后面。
                    let mut insert_at = range.1;
                    while insert_at > range.0 && lines[insert_at - 1].trim().is_empty() {
                        insert_at -= 1;
                    }
                    lines.splice(insert_at..insert_at, block);
                }
            }
        }
        None => {
            while lines
                .last()
                .map(|line| line.trim().is_empty())
                .unwrap_or(false)
            {
                lines.pop();
            }
            // 没编辑过的模板是裸 flow 序列（[]），去掉它，让新条目成为数组内容。
            if lines.len() == 1 && lines[0].trim() == "[]" {
                lines.clear();
            } else if lines
                .last()
                .map(|line| line.trim() == "[]")
                .unwrap_or(false)
            {
                lines.pop();
            }
            let mut block = vec![
                format!("- id: {entry_id}"),
                format!("  name: {}", yaml_string(entry_name)),
                String::from("  config:"),
            ];
            emit_yaml(config, INDENT_STEP * 2, &mut block)?;
            if value_is_empty_container(config) {
                block.truncate(3);
                block[2].push_str(" {}");
            }
            if !lines.is_empty()
                && !lines
                    .last()
                    .map(|line| line.trim().is_empty())
                    .unwrap_or(false)
            {
                lines.push(String::new());
            }
            lines.extend(block);
        }
    }
    Ok(join_lines(&lines))
}

fn value_is_empty_container(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.is_empty(),
        Value::Array(items) => items.is_empty(),
        _ => false,
    }
}

fn emit_yaml(value: &Value, indent: usize, out: &mut Vec<String>) -> Result<(), AppError> {
    let pad = " ".repeat(indent);
    match value {
        Value::Object(map) => {
            for (key, item) in map {
                let key = format!("{pad}{}:", yaml_key(key));
                match item {
                    Value::Object(nested) if !nested.is_empty() => {
                        out.push(key);
                        emit_yaml(item, indent + INDENT_STEP, out)?;
                    }
                    Value::Array(items) if !items.is_empty() => {
                        out.push(key);
                        emit_yaml(item, indent + INDENT_STEP, out)?;
                    }
                    _ => out.push(format!("{key} {}", yaml_scalar(item))),
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                match item {
                    Value::Object(map) if !map.is_empty() => {
                        let mut first = true;
                        for (key, nested) in map {
                            let prefix = if first {
                                format!("{pad}- {}:", yaml_key(key))
                            } else {
                                format!("{pad}  {}:", yaml_key(key))
                            };
                            first = false;
                            match nested {
                                Value::Object(inner) if !inner.is_empty() => {
                                    out.push(prefix);
                                    emit_yaml(nested, indent + INDENT_STEP * 2, out)?;
                                }
                                Value::Array(inner) if !inner.is_empty() => {
                                    out.push(prefix);
                                    emit_yaml(nested, indent + INDENT_STEP * 2, out)?;
                                }
                                _ => out.push(format!("{prefix} {}", yaml_scalar(nested))),
                            }
                        }
                    }
                    Value::Array(nested) if !nested.is_empty() => {
                        out.push(format!("{pad}-"));
                        emit_yaml(item, indent + INDENT_STEP, out)?;
                    }
                    _ => out.push(format!("{pad}- {}", yaml_scalar(item))),
                }
            }
        }
        _ => out.push(format!("{pad}{}", yaml_scalar(value))),
    }
    Ok(())
}

fn yaml_key(key: &str) -> String {
    if key.is_empty() || !is_plain_scalar(key) {
        double_quoted(key)
    } else {
        key.to_string()
    }
}

fn yaml_scalar(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => yaml_string(text),
        // 空集合必须还是集合：写成字符串会让 env / args 这类字段的 schema 校验失败。
        Value::Object(map) if map.is_empty() => "{}".to_string(),
        Value::Array(items) if items.is_empty() => "[]".to_string(),
        _ => double_quoted(&value.to_string()),
    }
}

fn yaml_string(text: &str) -> String {
    if text.is_empty() {
        return "\"\"".to_string();
    }
    if is_plain_scalar(text) && !looks_like_scalar_literal(text) {
        text.to_string()
    } else if text.contains('\n') || text.contains('\t') || text.contains('\\') {
        double_quoted(text)
    } else {
        format!("'{}'", text.replace('\'', "''"))
    }
}

fn looks_like_scalar_literal(text: &str) -> bool {
    matches!(
        text.to_ascii_lowercase().as_str(),
        "null" | "~" | "true" | "false" | "yes" | "no" | "on" | "off"
    ) || text.parse::<f64>().is_ok()
}

fn is_plain_scalar(text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    if text.trim() != text {
        return false;
    }
    let first = text.chars().next().unwrap();
    if "!&*|>%@`\"'#,[]{}?:- ".contains(first) {
        // 前导 - 后面不是空格时合法，例如 -1。
        let allowed_leading_dash = first == '-' && !text.starts_with("- ");
        let allowed_leading_question = first == '?' && !text.starts_with("? ");
        if !(allowed_leading_dash || allowed_leading_question) {
            return false;
        }
    }
    !text
        .chars()
        .any(|c| c.is_control() || c == '\n' || c == '\t')
        && !text.contains(": ")
        && !text.contains(" #")
        && !text.contains('\'')
        && !text.ends_with(':')
        && !text.starts_with(' ')
}

fn double_quoted(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| format!("\"{}\"", text.replace('"', "\\\"")))
}

const STATE_FILE_NAME: &str = "dsh_relay_state.json";
const BASE_URL_FIELD: &str = "baseURL";

const ISSUE_PROXY_DOWN: &str = "proxy_down";
const ISSUE_LEDGER_MISSING: &str = "ledger_missing";
const ISSUE_PORT_MISMATCH: &str = "port_mismatch";
const ISSUE_TARGET_MISSING: &str = "target_missing";
const ISSUE_ORPHANED_CONFIG: &str = "orphaned_config";

/// 一个 DSH 供应商的地址记录：接管前是什么、接管时写成了什么。
///
/// 落盘时只记 `relayed` 的条目；返回前端时则是「当前全量供应商」的现状（见 [`build_status`]）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DshRelayProvider {
    pub provider_id: String,
    #[serde(default)]
    pub name: String,
    /// 接管前的原始地址，退出/关闭接管时写回这里。
    #[serde(default)]
    pub original_base_url: Option<String>,
    /// 接管期间写给 DSH 的本机中转地址。
    #[serde(default)]
    pub relay_base_url: Option<String>,
    #[serde(default)]
    pub relayed: bool,
}

/// 落盘的接管快照，同时也是前端 `DshRelayStatus` 的主体。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DshRelaySnapshot {
    #[serde(default)]
    pub attached: bool,
    #[serde(default)]
    pub base_url: Option<String>,
    /// 永远序列化成数组：前端按数组遍历，`null` 会让它在 `.map` 上炸。
    #[serde(default)]
    pub providers: Vec<DshRelayProvider>,
}

/// 运行期自检结果：给前端/命令层判断现在是否健康，以及一键修复实际修好了什么。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DshRelayHealth {
    pub enabled: bool,
    /// 以账本为准的接管标记；文件里残留的中转地址另由 issues 报告。
    pub attached: bool,
    pub proxy_running: bool,
    pub proxy_port: Option<u16>,
    pub relay_base_url: Option<String>,
    /// 当前 DSH 配置里仍指向 /dsh/ 的供应商数量。
    pub live_providers: usize,
    /// 端口已漂移或转发目标缺失的供应商。
    pub stale_providers: Vec<String>,
    pub issues: Vec<String>,
    /// 只记录修复后在独立回读中确认已经消失的问题码。
    pub repaired: Vec<String>,
    pub ok: bool,
}

/// 纯分类结果；真正执行修复与落盘留在 self_check 里。
#[derive(Debug, Clone, Default, PartialEq)]
struct RelayHealthIssues {
    live_providers: usize,
    stale_providers: Vec<String>,
    issues: Vec<String>,
}

struct RelayObservation {
    enabled: bool,
    snapshot: DshRelaySnapshot,
    proxy_status: ProxyStatus,
    live: Vec<(String, LiveProvider)>,
}

impl RelayObservation {
    fn proxy_running(&self) -> bool {
        self.proxy_status.running && self.proxy_status.port != 0
    }

    fn proxy_port(&self) -> Option<u16> {
        self.proxy_running().then_some(self.proxy_status.port)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RelayRepairAction {
    StartProxy,
    Attach,
    Detach,
}

/// 请求转发时真正要用的东西：原始地址，外加兜底补认证要用的 api 类型和密钥。
#[derive(Debug, Clone)]
pub struct RelayTarget {
    pub base_url: String,
    pub api: Option<String>,
    pub api_key: Option<String>,
}

/// 内存里的转发目标表，`relay_target` 每次请求都会查它，避免逐请求读文件。
static TARGETS: LazyLock<RwLock<HashMap<String, RelayTarget>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));
static LOADED: AtomicBool = AtomicBool::new(false);

/// 接管快照文件（含供应商原始地址，不需要密钥，但仍按私有文件写）。
pub fn state_path() -> PathBuf {
    get_app_config_dir().join(STATE_FILE_NAME)
}

pub fn read_snapshot() -> DshRelaySnapshot {
    let path = state_path();
    let Ok(contents) = std::fs::read_to_string(&path) else {
        return DshRelaySnapshot::default();
    };
    serde_json::from_str(&contents).unwrap_or_else(|error| {
        log::warn!(
            "[DSH-Relay] 解析 {} 失败，按未接管处理: {error}",
            path.display()
        );
        DshRelaySnapshot::default()
    })
}

fn write_snapshot(snapshot: &DshRelaySnapshot) -> Result<(), String> {
    let path = state_path();
    let json = serde_json::to_string_pretty(snapshot)
        .map_err(|error| format!("序列化 DSH 中转状态失败: {error}"))?;
    atomic_write_private(&path, json.as_bytes())
        .map_err(|error| format!("写入 {} 失败: {error}", path.display()))
}

/// 这个地址是不是本机中转地址（自己转给自己会打转）。
///
/// 只认「回环主机 + `/dsh/` 路径」：上游本来就可能是回环（Ollama 之类），所以不能只看主机。
pub fn is_relay_url(base_url: &str) -> bool {
    let Ok(url) = url::Url::parse(base_url) else {
        return false;
    };
    http_client::is_loopback_url(base_url) && url.path().starts_with("/dsh/")
}

/// 只接受「非空且不是中转地址」的地址：原始地址一旦本身是中转地址，退出时就会把死端口
/// 写回 DSH，那比不恢复更糟。
fn direct_url(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty() && !is_relay_url(value)).then(|| value.to_string())
}

/// 账本里记着的原始地址。
fn ledger_original(snapshot: &DshRelaySnapshot, provider_id: &str) -> Option<String> {
    snapshot
        .providers
        .iter()
        .find(|entry| entry.provider_id == provider_id)
        .and_then(|entry| entry.original_base_url.as_deref())
        .and_then(direct_url)
}

/// 从中转地址里取出它指向的本机代理 origin（`http://127.0.0.1:15721`）。
fn relay_origin(base_url: &str) -> Option<String> {
    let url = url::Url::parse(base_url).ok()?;
    let host = url.host_str()?;
    let port = url.port_or_known_default()?;
    Some(format!("{}://{host}:{port}", url.scheme()))
}

fn relay_url_port(base_url: &str) -> Option<u16> {
    url::Url::parse(base_url)
        .ok()
        .and_then(|url| url.port_or_known_default())
}

/// 按固定顺序、互斥地算出五类问题。纯函数，不读文件、不改代理，方便把每一种漂移都钉进单测。
fn assess_health(
    enabled: bool,
    attached: bool,
    proxy_running: bool,
    proxy_port: Option<u16>,
    live: &[(String, LiveProvider)],
    target_exists: impl Fn(&str) -> bool,
) -> RelayHealthIssues {
    let relayed: Vec<(&str, &str)> = live
        .iter()
        .filter_map(|(provider_id, provider)| {
            provider
                .base_url
                .as_deref()
                .filter(|base_url| is_relay_url(base_url))
                .map(|base_url| (provider_id.as_str(), base_url))
        })
        .collect();
    let proxy_running = proxy_running && proxy_port.is_some_and(|port| port != 0);
    let mut result = RelayHealthIssues {
        live_providers: relayed.len(),
        ..RelayHealthIssues::default()
    };

    if enabled && !proxy_running {
        result.issues.push(ISSUE_PROXY_DOWN.to_string());
    }
    if !enabled && (attached || !relayed.is_empty()) {
        result.issues.push(ISSUE_ORPHANED_CONFIG.to_string());
    }
    if enabled && (!attached || relayed.is_empty()) {
        result.issues.push(ISSUE_LEDGER_MISSING.to_string());
    }

    let mut port_mismatch = false;
    let mut target_missing = false;
    for (provider_id, base_url) in relayed.into_iter().filter(|_| enabled) {
        let mut stale = false;
        if proxy_running && relay_url_port(base_url) != proxy_port {
            stale = true;
            port_mismatch = true;
        }
        if !target_exists(provider_id) {
            stale = true;
            target_missing = true;
        }
        if stale && !result.stale_providers.iter().any(|id| id == provider_id) {
            result.stale_providers.push(provider_id.to_string());
        }
    }
    if port_mismatch {
        result.issues.push(ISSUE_PORT_MISMATCH.to_string());
    }
    if target_missing {
        result.issues.push(ISSUE_TARGET_MISSING.to_string());
    }
    result
}

/// 修复动作只由本次回读出的问题决定。`repair=false` 永远返回空计划，保证干跑不动任何状态。
fn plan_repair(
    repair: bool,
    enabled: bool,
    assessment: &RelayHealthIssues,
) -> Vec<RelayRepairAction> {
    if !repair {
        return Vec::new();
    }
    let has = |issue: &str| assessment.issues.iter().any(|value| value == issue);
    let mut actions = Vec::new();
    if enabled {
        if has(ISSUE_PROXY_DOWN) {
            actions.push(RelayRepairAction::StartProxy);
        }
        if has(ISSUE_LEDGER_MISSING) || has(ISSUE_PORT_MISMATCH) || has(ISSUE_TARGET_MISSING) {
            actions.push(RelayRepairAction::Attach);
        }
    } else if has(ISSUE_ORPHANED_CONFIG) {
        actions.push(RelayRepairAction::Detach);
    }
    actions
}

fn observed_relay_base_url(
    proxy_running: bool,
    proxy_address: &str,
    proxy_port: Option<u16>,
    snapshot: &DshRelaySnapshot,
    live: &[(String, LiveProvider)],
) -> Option<String> {
    if proxy_running {
        if let Some(port) = proxy_port.filter(|port| *port != 0) {
            return Some(proxy_origin(proxy_address, port));
        }
    }
    snapshot.base_url.clone().or_else(|| {
        live.iter().find_map(|(_, provider)| {
            provider
                .base_url
                .as_deref()
                .filter(|base_url| is_relay_url(base_url))
                .and_then(relay_origin)
        })
    })
}

/// 是否处于接管状态。
///
/// 不只看账本：账本可能被上一版恢复失败时清掉，而文件里还留着中转地址——那种状态同样
/// 需要退出时救回来，否则用户就一直卡在中转端口上（真实反馈过的问题）。
#[allow(dead_code)] // 留给后续 UI / 测试用，别按未使用删掉。
pub fn is_attached() -> bool {
    if read_snapshot().attached {
        return true;
    }
    live_has_relay().unwrap_or(false)
}

/// DSH 里现在还有没有指向中转端口的地址。
fn live_has_relay() -> Result<bool, String> {
    Ok(live_providers()?
        .iter()
        .any(|(_, provider)| provider.base_url.as_deref().is_some_and(is_relay_url)))
}

/// 账本里记着的原始地址（接管期间把原生配置回流数据库时用）。
///
/// 不看 `attached`：接管标记丢了但账本条目还在的历史状态，也要拿它去修数据库里的中转地址。
#[allow(dead_code)] // 留给后续 UI / 测试用，别按未使用删掉。
pub fn recorded_original(provider_id: &str) -> Option<String> {
    ledger_original(&read_snapshot(), provider_id)
}

/// 把从 DSH 原生配置读到的 `baseURL` 还原成用户在 CC Switch 里看到和编辑的上游地址。
///
/// 接管期间原生文件里是 `/dsh/<id>`。展示、编辑和落库前都必须先换回账本里的原始地址；
/// 只有确认是直连地址时才原样返回。账本缺失时可用数据库里已有的直连地址兜底，但绝不把
/// 另一个中转地址当上游。查不到返回 `None`，由调用方拒绝把中转地址写进数据库。
pub fn canonical_upstream_base_url(
    snapshot: &DshRelaySnapshot,
    provider_id: &str,
    live_base_url: &str,
    fallback: Option<&str>,
) -> Option<String> {
    let live_base_url = live_base_url.trim();
    if live_base_url.is_empty() {
        return None;
    }
    if !is_relay_url(live_base_url) {
        return Some(live_base_url.to_string());
    }
    ledger_original(snapshot, provider_id).or_else(|| fallback.and_then(direct_url))
}

/// 设置页要的完整状态：接管标记 + **当前 DSH 里所有供应商的现状**。
///
/// 读失败不会报错（设置页只是展示），但会保留上一次算出来的转发目标表。
pub fn status() -> DshRelaySnapshot {
    let snapshot = read_snapshot();
    let live = match live_providers() {
        Ok(live) => live,
        Err(error) => {
            log::warn!("[DSH-Relay] 读取 DeepSeek Harness 配置失败: {error}");
            Vec::new()
        }
    };
    apply_targets(&snapshot, &live);
    build_status(&snapshot, &live)
}

/// 某个供应商当前的转发目标；没接管就是 `None`。
pub fn relay_target(provider_id: &str) -> Option<RelayTarget> {
    if !LOADED.load(Ordering::Relaxed) {
        refresh_targets();
    }
    cached_target(provider_id)
}

fn cached_target(provider_id: &str) -> Option<RelayTarget> {
    let targets = TARGETS
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    targets.get(provider_id).cloned()
}

/// 按账本重建内存里的转发目标表（接管时请求要转去原始地址）。
fn refresh_targets() {
    let snapshot = read_snapshot();
    match live_providers() {
        Ok(live) => apply_targets(&snapshot, &live),
        Err(error) => {
            log::warn!("[DSH-Relay] 读取 DeepSeek Harness 配置失败: {error}");
            apply_targets(&snapshot, &[]);
        }
    }
}

fn targets_from(
    snapshot: &DshRelaySnapshot,
    live: &[(String, LiveProvider)],
) -> HashMap<String, RelayTarget> {
    let mut targets = HashMap::new();
    if snapshot.attached {
        for provider in snapshot.providers.iter().filter(|entry| entry.relayed) {
            let Some(original) = provider
                .original_base_url
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
            else {
                continue;
            };
            if is_relay_url(original) {
                log::warn!(
                    "[DSH-Relay] 供应商 `{}` 记录的原始地址本身就是中转地址，跳过",
                    provider.provider_id
                );
                continue;
            }
            let auth = live
                .iter()
                .find(|(provider_id, _)| provider_id == &provider.provider_id)
                .map(|(_, entry)| entry);
            targets.insert(
                provider.provider_id.clone(),
                RelayTarget {
                    base_url: original.to_string(),
                    api: auth.and_then(|entry| entry.api.clone()),
                    api_key: auth.and_then(|entry| entry.api_key.clone()),
                },
            );
        }
    }
    targets
}

fn apply_targets(snapshot: &DshRelaySnapshot, live: &[(String, LiveProvider)]) {
    *TARGETS
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = targets_from(snapshot, live);
    LOADED.store(true, Ordering::Relaxed);
}

/// DSH 当前真实的供应商：来源（官方 / pi-ai）、地址、api 类型与解析好的密钥。
///
/// 用 `Vec` 而不是 `HashMap`：设置页按 DSH 配置里的顺序展示，顺序要稳定。
#[derive(Debug, Clone)]
struct LiveProvider {
    name: String,
    source: NativeProviderSource,
    base_url: Option<String>,
    api: Option<String>,
    api_key: Option<String>,
}

/// 读 DSH 原生配置。失败必须向上报——把「读不到」当成「供应商没了」会丢掉原始地址。
///
/// Windows 上 DSH 的 watcher（chokidar 的 `awaitWriteFinish` 轮询）、杀毒软件和索引器会
/// 短暂独占这个 YAML，读也会撞上共享冲突。一次读失败就返回 Err 的后果很严重：用户点「切回
/// 直连」会直接失败并停在原来的中转地址上，所以他点了等于没点。这里用短退避重试几次，
/// 把「文件正被占用」和「文件真的读不了」区分开。
fn live_providers() -> Result<Vec<(String, LiveProvider)>, String> {
    const ATTEMPTS: u32 = 6;
    let mut last = String::new();
    for attempt in 0..ATTEMPTS {
        match read_live_providers() {
            Ok(live) => return Ok(live),
            Err(error) => {
                last = error;
                if attempt + 1 < ATTEMPTS {
                    log::debug!(
                        "[DSH-Relay] 读取 DSH 配置失败（第 {} 次），稍后重试: {last}",
                        attempt + 1
                    );
                    std::thread::sleep(std::time::Duration::from_millis(u64::from(
                        40 * (attempt + 1),
                    )));
                }
            }
        }
    }
    Err(last)
}

fn read_live_providers() -> Result<Vec<(String, LiveProvider)>, String> {
    let state = read_native_state()
        .map_err(|error| format!("读取 DeepSeek Harness 配置失败: {error}"))?;
    Ok(state
        .providers
        .into_iter()
        .map(|(provider_id, provider)| {
            let text = |field: &str| {
                provider
                    .config
                    .get(field)
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(ToOwned::to_owned)
            };
            (
                provider_id,
                LiveProvider {
                    name: provider.name.clone(),
                    source: provider.source,
                    base_url: text(BASE_URL_FIELD),
                    api: text("api"),
                    api_key: text("apiKey"),
                },
            )
        })
        .collect())
}

/// 把「账本 + 当前原生状态」拼成前端状态。
///
/// `providers` 是 DSH 里所有供应商的全量现状，而不只是被接管的那几个：
/// 前端要能同时显示「哪些走中转、续口指向哪、原始地址是什么」。
///
/// 「有没有在走中转」按**文件里的实际地址**算，不按账本算：账本和文件不同步时，
/// 界面必须显示真实情况（否则用户点了切回直连、界面说已断开，实际还在走中转）。
fn build_status(snapshot: &DshRelaySnapshot, live: &[(String, LiveProvider)]) -> DshRelaySnapshot {
    let any_relay = live
        .iter()
        .any(|(_, provider)| provider.base_url.as_deref().is_some_and(is_relay_url));
    let providers = live
        .iter()
        .map(|(provider_id, provider)| {
            let current = provider.base_url.clone().filter(|value| !value.is_empty());
            let relayed = current.as_deref().is_some_and(is_relay_url);
            let recorded = snapshot
                .providers
                .iter()
                .find(|entry| entry.provider_id == *provider_id)
                .and_then(|entry| entry.original_base_url.clone())
                .filter(|value| !is_relay_url(value));
            DshRelayProvider {
                provider_id: provider_id.clone(),
                name: provider.name.clone(),
                // 账本里的原始地址优先：接管期间原生地址是中转地址，直接显示会把用户吓到。
                original_base_url: recorded
                    .or_else(|| current.clone().filter(|value| !is_relay_url(value))),
                relay_base_url: if relayed { current } else { None },
                relayed,
            }
        })
        .collect();
    DshRelaySnapshot {
        // 文件里还有中转地址就算接管中：这样前端一定会给出「切回直连」的入口。
        attached: snapshot.attached || any_relay,
        // 账本丢了但地址还在中转时，从地址本身还原出代理 origin，别让界面显示空端口。
        base_url: snapshot.base_url.clone().or_else(|| {
            live.iter().find_map(|(_, provider)| {
                provider
                    .base_url
                    .as_deref()
                    .filter(|value| is_relay_url(value))
                    .and_then(relay_origin)
            })
        }),
        providers,
    }
}

/// 一次接管的计划：把 `provider` 的中转地址写进去，原始地址记下来。
struct AttachPlan {
    provider_id: String,
    name: String,
    source: NativeProviderSource,
    original_base_url: String,
    relay_base_url: String,
}

impl AttachPlan {
    fn entry(&self) -> DshRelayProvider {
        DshRelayProvider {
            provider_id: self.provider_id.clone(),
            name: self.name.clone(),
            original_base_url: Some(self.original_base_url.clone()),
            relay_base_url: Some(self.relay_base_url.clone()),
            relayed: true,
        }
    }
}

/// 算出这次要接管谁、原始地址是什么。纯函数，方便单测。
///
/// 关键点：DSH 里已经是中转地址时**只能**沿用账本里的原始地址——重复接管绝不能把中转地址
/// 记成「原始地址」，否则退出时会把死端口写回 DSH。账本里没有（历史版本丢过账本）时再查
/// 数据库/备份（`resolve`）；仍然找不到就跳过这个供应商：宁可少接管一条，也不能记错原始地址。
fn plan_attach(
    previous: &DshRelaySnapshot,
    origin: &str,
    live: &[(String, LiveProvider)],
    resolve: impl Fn(&str, NativeProviderSource) -> Option<String>,
) -> Vec<AttachPlan> {
    let origin = origin.trim_end_matches('/');
    let mut plans = Vec::with_capacity(live.len());
    for (provider_id, provider) in live {
        let current = provider
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let original = match current {
            Some(value) if is_relay_url(value) => {
                ledger_original(previous, provider_id).or_else(|| {
                    let resolved = resolve(provider_id, provider.source);
                    if resolved.is_some() {
                        log::info!(
                            "[DSH-Relay] 供应商 `{provider_id}` 的原始地址已从数据库/备份找回"
                        );
                    }
                    resolved
                })
            }
            Some(value) => Some(value.to_string()),
            None => None,
        };
        let Some(original) = original else {
            log::warn!("[DSH-Relay] 供应商 `{provider_id}` 没有可用的原始地址，跳过接管");
            continue;
        };
        plans.push(AttachPlan {
            provider_id: provider_id.clone(),
            name: provider.name.clone(),
            source: provider.source,
            original_base_url: original,
            relay_base_url: format!("{origin}/dsh/{provider_id}"),
        });
    }
    plans
}

/// 接管：把每个有 `baseURL` 的供应商改写到当前监听端口，并记下原始地址。
///
/// 顺序是「先记账、后改配置」：两步之间被强杀时，账本已经指向可恢复的原始地址；
/// 反过来（先改配置再记账）一旦崩在中间，原始地址就永久丢了。
pub async fn attach(
    proxy_service: &ProxyService,
    database: Option<&Database>,
) -> Result<DshRelaySnapshot, String> {
    let proxy_status = ensure_running(proxy_service).await?;
    let origin = proxy_origin(&proxy_status.address, proxy_status.port);
    let previous = read_snapshot();
    let live = live_providers()?;
    let resolve = |provider_id: &str, source: NativeProviderSource| {
        resolve_original(provider_id, source, database)
    };
    let plans = plan_attach(&previous, &origin, &live, resolve);
    if plans.is_empty() {
        return Err("DSH 里没有可接管的供应商（需要先有 baseURL）".to_string());
    }

    // 第一步：把「将要被改写」的全部条目记进账本，再动配置。
    // 上一轮的账本条目也要带上：它们记着还没恢复成功的原始地址，丢掉就再也查不回来了。
    let carried = prune_journal(&previous, &live);
    let mut journal = carried
        .iter()
        .filter(|entry| {
            !plans
                .iter()
                .any(|plan| plan.provider_id == entry.provider_id)
        })
        .cloned()
        .collect::<Vec<_>>();
    journal.extend(plans.iter().map(AttachPlan::entry));
    let mut snapshot = DshRelaySnapshot {
        attached: true,
        base_url: Some(origin.clone()),
        providers: journal,
    };
    write_snapshot(&snapshot)?;

    // 第二步：逐条改原生配置。
    let mut failed: Vec<String> = Vec::new();
    for plan in &plans {
        if let Err(error) = write_base_url(&plan.provider_id, plan.source, &plan.relay_base_url) {
            log::warn!(
                "[DSH-Relay] 接管供应商 `{}` 失败: {error}",
                plan.provider_id
            );
            failed.push(plan.provider_id.clone());
        }
    }
    if !failed.is_empty() {
        // 写失败的供应商没被动过：把上一轮记着的原始地址放回去，别让一次写失败把台账抹掉。
        snapshot
            .providers
            .retain(|entry| !failed.contains(&entry.provider_id));
        for entry in carried
            .iter()
            .filter(|entry| failed.contains(&entry.provider_id))
        {
            let mut entry = entry.clone();
            entry.relayed = live
                .iter()
                .find(|(provider_id, _)| provider_id == &entry.provider_id)
                .and_then(|(_, provider)| provider.base_url.as_deref())
                .is_some_and(is_relay_url);
            snapshot.providers.push(entry);
        }
        if failed.len() == plans.len() {
            // 一个都没写成：把账本退回接管前的样子，别让退出钩子去「恢复」没被动过的配置。
            let _ = write_snapshot(&DshRelaySnapshot {
                attached: previous.attached,
                base_url: previous.base_url.clone(),
                providers: carried,
            });
            refresh_targets();
            return Err("接管 DSH 供应商地址失败，已保持原样".to_string());
        }
        if let Err(error) = write_snapshot(&snapshot) {
            log::warn!("[DSH-Relay] 更新接管账本失败: {error}");
        }
    }

    refresh_targets();
    log::info!(
        "[DSH-Relay] 已接管 {} 个 DSH 供应商 -> {origin}/dsh/*",
        plans.len() - failed.len()
    );
    Ok(status())
}

async fn observe_relay_state(proxy_service: &ProxyService) -> RelayObservation {
    let (enabled, _) = settings::get_dsh_relay_flags();
    let snapshot = read_snapshot();
    let proxy_status = match proxy_service.get_status().await {
        Ok(status) => status,
        Err(error) => {
            log::warn!("[DSH-Relay] 自检读取代理状态失败: {error}");
            ProxyStatus::default()
        }
    };
    let live = match live_providers() {
        Ok(live) => live,
        Err(error) => {
            log::warn!("[DSH-Relay] 自检读取 DSH 配置失败: {error}");
            Vec::new()
        }
    };
    RelayObservation {
        enabled,
        snapshot,
        proxy_status,
        live,
    }
}

fn assess_observation(observation: &RelayObservation) -> RelayHealthIssues {
    let targets = targets_from(&observation.snapshot, &observation.live);
    assess_health(
        observation.enabled,
        observation.snapshot.attached,
        observation.proxy_status.running,
        observation.proxy_port(),
        &observation.live,
        |provider_id| targets.contains_key(provider_id),
    )
}

fn health_from(
    observation: RelayObservation,
    assessment: RelayHealthIssues,
    before: &[String],
) -> DshRelayHealth {
    let repaired = before
        .iter()
        .filter(|issue| !assessment.issues.iter().any(|current| current == *issue))
        .cloned()
        .collect();
    DshRelayHealth {
        enabled: observation.enabled,
        attached: observation.snapshot.attached,
        proxy_running: observation.proxy_running(),
        proxy_port: observation.proxy_port(),
        relay_base_url: observed_relay_base_url(
            observation.proxy_running(),
            &observation.proxy_status.address,
            observation.proxy_port(),
            &observation.snapshot,
            &observation.live,
        ),
        live_providers: assessment.live_providers,
        stale_providers: assessment.stale_providers,
        issues: assessment.issues,
        repaired,
        ok: false,
    }
}

/// 运行期自检；只有显式 repair=true 才动代理、账本或 DSH 地址。
///
/// 修复结果不信任任何动作自己的返回值：全部执行完后再独立回读一次，只有新状态里
/// 确实消失的问题码才进入 repaired。单项修复失败只记 warn，剩下能修的问题继续修。
pub async fn self_check(
    proxy_service: &ProxyService,
    database: &Database,
    repair: bool,
) -> DshRelayHealth {
    let initial_observation = observe_relay_state(proxy_service).await;
    let initial_issues = assess_observation(&initial_observation);
    let mut before_observation = initial_observation;
    let mut before_issues = initial_issues.clone();
    let mut repair_before_issues = initial_issues.issues;
    let mut start_attempted = false;

    // 只要准备修复且接管仍开启，就先把代理拉起来，再用真实监听端口做后续地址判定。
    // 否则代理关着时没有当前端口，启动后才发现端口漂移会漏掉同一轮修复。
    if repair && before_observation.enabled && before_observation.proxy_port().is_none() {
        start_attempted = true;
        if let Err(error) = ensure_running(proxy_service).await {
            log::warn!("[DSH-Relay] 运行期自检启动代理失败: {error}");
        }
        before_observation = observe_relay_state(proxy_service).await;
        before_issues = assess_observation(&before_observation);
        // 代理启动后才可见的漂移也属于本轮修复前状态，修复成功时同样应进入 repaired。
        for issue in &before_issues.issues {
            if !repair_before_issues.contains(issue) {
                repair_before_issues.push(issue.clone());
            }
        }
    }

    let actions = plan_repair(repair, before_observation.enabled, &before_issues)
        .into_iter()
        .filter(|action| !(start_attempted && *action == RelayRepairAction::StartProxy));

    for action in actions {
        let outcome: Result<(), String> = match action {
            RelayRepairAction::StartProxy => ensure_running(proxy_service).await.map(|_| ()),
            RelayRepairAction::Attach => attach(proxy_service, Some(database)).await.map(|_| ()),
            RelayRepairAction::Detach => detach_with(Some(database)).map(|_| ()),
        };
        if let Err(error) = outcome {
            log::warn!("[DSH-Relay] 运行期自检修复 {:?} 失败: {error}", action);
        }
    }

    let after_observation = observe_relay_state(proxy_service).await;
    let after_issues = assess_observation(&after_observation);
    // 干跑没有“修复动作”，即使外部状态恰好变化，也不能把消失的码记成 repaired。
    let repair_baseline: &[String] = if repair { &repair_before_issues } else { &[] };
    let mut health = health_from(after_observation, after_issues, repair_baseline);
    health.ok = health.issues.is_empty();
    health
}
/// 一条要恢复的记录：哪个供应商、它的地址该换回什么。
#[derive(Debug, Clone)]
struct RestoreItem {
    provider_id: String,
    name: String,
    source: NativeProviderSource,
    original_base_url: String,
}

impl RestoreItem {
    fn leftover(&self) -> DshRelayProvider {
        DshRelayProvider {
            provider_id: self.provider_id.clone(),
            name: self.name.clone(),
            original_base_url: Some(self.original_base_url.clone()),
            relay_base_url: None,
            relayed: true,
        }
    }
}

/// 一次恢复的计划。
#[derive(Debug, Default)]
struct RestorePlan {
    /// 能换回直连的条目。
    items: Vec<RestoreItem>,
    /// 指向中转地址、但任何来源都查不到原始地址的条目：留着，等人工处理。
    unknown: Vec<DshRelayProvider>,
}

/// 算出这次要恢复谁。纯函数，方便单测。
///
/// 判定只看**当前地址是不是中转地址**，不再和账本里记的中转地址比对字符串。
/// 上一版正是因为「账本里的端口号和文件里的不一样」跳过了恢复、随后又把账本清空，
/// 地址就永久停在中转端口上了。用户在 DSH 里手改成的直连地址不受影响（不匹配就不动）。
fn plan_restore(
    snapshot: &DshRelaySnapshot,
    live: &[(String, LiveProvider)],
    resolve: impl Fn(&str, NativeProviderSource) -> Option<String>,
) -> RestorePlan {
    let mut plan = RestorePlan::default();
    for (provider_id, provider) in live {
        let Some(current) = provider
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            continue;
        };
        if !is_relay_url(current) {
            continue;
        }
        let original = ledger_original(snapshot, provider_id)
            .or_else(|| resolve(provider_id, provider.source));
        match original {
            Some(original_base_url) => plan.items.push(RestoreItem {
                provider_id: provider_id.clone(),
                name: provider.name.clone(),
                source: provider.source,
                original_base_url,
            }),
            None => {
                log::warn!(
                    "[DSH-Relay] 供应商 `{provider_id}` 指向中转地址，但账本、数据库和备份里都查不到原始地址"
                );
                plan.unknown.push(DshRelayProvider {
                    provider_id: provider_id.clone(),
                    name: provider.name.clone(),
                    original_base_url: None,
                    relay_base_url: Some(current.to_string()),
                    relayed: true,
                });
            }
        }
    }
    plan
}

/// 恢复的重试轮数。Windows 上目标文件常被 Harness 的 watcher 占着，一次写不成很正常。
const RESTORE_ROUNDS: usize = 3;

/// 执行恢复计划：逐条写回原始地址，然后**回读核对**。
///
/// 只写一次就宣布成功是不够的——写失败、或者别的进程把文件覆盖回去，用户明明点了「切回
/// 直连」而 DSH 还在走中转。所以每一轮写完都回读文件，剩下的下一轮再写；最后仍然指向中转
/// 的条目作为 leftovers 交回调用方，写进账本留档，退出/下次启动继续重试。
fn run_restore(
    plan: RestorePlan,
    write: impl Fn(&str, NativeProviderSource, &str) -> Result<(), String>,
    read_live: impl Fn() -> Result<Vec<(String, LiveProvider)>, String>,
) -> (usize, Vec<DshRelayProvider>) {
    let mut pending = plan.items;
    let mut leftovers = plan.unknown;
    let mut restored = 0usize;

    for round in 0..RESTORE_ROUNDS {
        if pending.is_empty() {
            break;
        }
        if round > 0 {
            std::thread::sleep(std::time::Duration::from_millis(120));
        }
        for item in &pending {
            if let Err(error) = write(&item.provider_id, item.source, &item.original_base_url) {
                log::warn!(
                    "[DSH-Relay] 恢复供应商 `{}` 的原始地址失败（第 {} 轮）: {error}",
                    item.provider_id,
                    round + 1
                );
            }
        }
        // 以文件里的实际值为准，不信写操作自己的返回值。
        let live = match read_live() {
            Ok(live) => live,
            Err(error) => {
                log::warn!("[DSH-Relay] 恢复后回读 DSH 配置失败，下一轮再核对: {error}");
                continue;
            }
        };
        let mut retry = Vec::new();
        for item in std::mem::take(&mut pending) {
            let current = live
                .iter()
                .find(|(provider_id, _)| provider_id == &item.provider_id)
                .and_then(|(_, provider)| provider.base_url.clone())
                .filter(|value| !value.is_empty());
            if current.as_deref().is_some_and(is_relay_url) {
                retry.push(item);
            } else {
                restored += 1;
            }
        }
        pending = retry;
    }

    leftovers.extend(pending.iter().map(RestoreItem::leftover));
    (restored, leftovers)
}

/// 账本里还值得留的条目：供应商还在 DSH 配置里。
///
/// 不在的恢复不了，留着只会让状态变脏；恢复成功的把 `relayed` 放下（它们现在是直连），
/// 条目继续留作原始地址台账。
fn prune_journal(
    snapshot: &DshRelaySnapshot,
    live: &[(String, LiveProvider)],
) -> Vec<DshRelayProvider> {
    snapshot
        .providers
        .iter()
        .filter(|entry| {
            live.iter()
                .any(|(provider_id, _)| provider_id == &entry.provider_id)
        })
        .map(|entry| DshRelayProvider {
            relayed: false,
            relay_base_url: None,
            ..entry.clone()
        })
        .collect()
}

/// 取消接管：把 DSH 里所有**指向中转端口**的地址换回原始地址。
///
/// 恢复范围不只账本里的条目：账本被清空、或者文件被改回中转地址的历史状态，也在这里一并
/// 救回来（原始地址依次查账本 → 数据库 → patch 备份 → Harness 的 recovery 目录）。
/// 只有真的换来回了才放下 `attached`；换不回来的留在账本里（`attached` 保持 true）等下次重试。
///
/// `database` 是可选的兜底来源：账本丢失时用它找原始地址，拿不到就只能记进 leftovers。
pub fn detach_with(database: Option<&Database>) -> Result<DshRelaySnapshot, String> {
    let snapshot = read_snapshot();
    // 读不到 DSH 配置就别动账本，否则原始地址会随着一次读失败一起消失。
    let live = live_providers()?;
    let resolve = |provider_id: &str, source: NativeProviderSource| {
        resolve_original(provider_id, source, database)
    };
    let plan = plan_restore(&snapshot, &live, resolve);

    if plan.items.is_empty() && plan.unknown.is_empty() {
        if snapshot.attached {
            let journal = prune_journal(&snapshot, &live);
            write_snapshot(&DshRelaySnapshot {
                attached: false,
                base_url: None,
                providers: journal,
            })?;
            log::info!("[DSH-Relay] DSH 里已经是直连地址，账本标记为未接管");
        }
        refresh_targets();
        return Ok(status());
    }

    let (restored, leftovers) = run_restore(plan, write_base_url, live_providers);

    // 账本永远不清空：条目留着当「原始地址台账」。万一 Harness 之后又把这个文件写回中转
    // 地址，下次自检还能照着台账再恢复一遍；清掉就永久丢了。
    let mut journal = prune_journal(&snapshot, &live)
        .into_iter()
        .filter(|entry| {
            !leftovers
                .iter()
                .any(|leftover| leftover.provider_id == entry.provider_id)
        })
        .collect::<Vec<_>>();
    journal.extend(leftovers.iter().cloned());
    let attached = !leftovers.is_empty();
    write_snapshot(&DshRelaySnapshot {
        attached,
        base_url: snapshot.base_url.clone(),
        providers: journal,
    })?;
    refresh_targets();

    if attached {
        log::warn!(
            "[DSH-Relay] {} 个 DSH 供应商的原始地址没换回来（已恢复 {restored} 个），下次启动/退出继续重试",
            leftovers.len()
        );
    } else {
        log::info!("[DSH-Relay] 已恢复 {restored} 个 DSH 供应商的原始地址");
    }
    Ok(status())
}

/// 原始地址的外部来源，按可靠性排序：CC Switch 数据库 → patch 备份 → Harness 自己的恢复副本。
///
/// 只会在账本里查不到时用（账本丢失、或者接管前的记录被上一版抹掉）。
fn resolve_original(
    provider_id: &str,
    source: NativeProviderSource,
    database: Option<&Database>,
) -> Option<String> {
    database_original(provider_id, database)
        .or_else(|| {
            entry_base_url(
                &backup_path(&primary_patch_path()),
                source,
                provider_id,
            )
        })
        .or_else(|| recovery_original(provider_id, source))
}

/// CC Switch 数据库里那条 DSH 供应商的 `baseURL`。
///
/// DSH 写配置只改单行、且接管期间 `sync_native_locked` 会用账本里的原始地址修数据库，
/// 所以这里的值基本总是干净的。只在账本缺失时作为兜底，不当成唯一真相。
fn database_original(provider_id: &str, database: Option<&Database>) -> Option<String> {
    let database = database?;
    let providers =
        match database.get_all_providers(&crate::app_config::AppType::Dsh) {
            Ok(providers) => providers,
            Err(error) => {
                log::warn!("[DSH-Relay] 读取数据库里的 DSH 供应商失败: {error}");
                return None;
            }
        };
    providers
        .get(provider_id)?
        .settings_config
        .get(BASE_URL_FIELD)
        .and_then(Value::as_str)
        .and_then(direct_url)
}

/// Harness 自己在 `$DSH_HOME/recovery/` 留的配置副本（新→旧）。
fn recovery_original(provider_id: &str, source: NativeProviderSource) -> Option<String> {
    let file_name = primary_patch_path().file_name()?.to_owned();
    let mut candidates: Vec<PathBuf> = std::fs::read_dir(dsh_home().join("recovery"))
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path().join(&file_name))
        .filter(|path| path.is_file())
        .collect();
    candidates.sort_by_key(|path| {
        std::fs::metadata(path)
            .and_then(|meta| meta.modified())
            .ok()
    });
    candidates.reverse();
    candidates
        .iter()
        .find_map(|path| entry_base_url(path, source, provider_id))
}

/// 从某个 patch 文件里读一个供应商的 `baseURL`。
fn entry_base_url(
    path: &std::path::Path,
    source: NativeProviderSource,
    provider_id: &str,
) -> Option<String> {
    if !path.is_file() {
        return None;
    }
    let config = read_entry_config(
        path,
        match source {
            NativeProviderSource::DeepSeek => OFFICIAL_ENTRY_ID,
            NativeProviderSource::PiAi => PI_AI_ENTRY_ID,
        },
    )
    .ok()??;
    let value = match source {
        NativeProviderSource::DeepSeek => config.get(BASE_URL_FIELD)?.as_str()?,
        NativeProviderSource::PiAi => config
            .get("providers")?
            .get(provider_id)?
            .get(BASE_URL_FIELD)?
            .as_str()?,
    };
    direct_url(value)
}

/// 启动自检：**按设置里的开关决定**，不以账本里的 `attached` 为准。
///
/// 正常退出会清账本（`attached=false`），所以只看 `attached` 的话，开机后开关还开着
/// 但 DSH 已经直连了，用户得手动关一次再开一次才能回到接管态。
///
/// 开关关着时也要扫一遍原生配置：账本丢过、文件里却还是中转地址的状态必须在这里救回来，
/// 否则 DSH 会一直连一个没启动的端口。
pub async fn heal_on_startup(proxy_service: &ProxyService, database: &Database) {
    let (relay_enabled, _) = crate::settings::get_dsh_relay_flags();
    if relay_enabled {
        // 开关就是状态：不管上次留没留账本，都按当前端口重新接管（attach 幂等）。
        match attach(proxy_service, Some(database)).await {
            Ok(_) => log::info!("[DSH-Relay] 启动自检：已按当前端口接管 DSH"),
            Err(error) => {
                log::warn!("[DSH-Relay] 启动自检接管失败，改为恢复原始地址: {error}");
                if let Err(error) = detach_with(Some(database)) {
                    log::warn!("[DSH-Relay] 启动自检恢复原始地址失败: {error}");
                }
                // 开关必须写回 false：界面完全按服务端状态渲染，不能显示「开着」却没接管。
                if let Err(error) = crate::settings::set_dsh_relay_enabled(false) {
                    log::warn!("[DSH-Relay] 写回 DSH 中转开关失败: {error}");
                }
                // attach 会先拉起共用的本地代理，再计算接管计划；失败时不能把一个
                // 只为本轮自检启动、又没有其他路由用户的服务留在后台。
                if !crate::mode::current::any_proxy()
                    && !crate::settings::get_dsh_relay_flags().0
                    && proxy_service.is_running().await
                {
                    if let Err(error) = proxy_service.stop().await {
                        log::warn!("[DSH-Relay] 清理自检失败后遗留的本地代理失败: {error}");
                    }
                }
            }
        }
        return;
    }

    let orphaned = read_snapshot().attached || live_has_relay().unwrap_or(false);
    if orphaned {
        log::info!("[DSH-Relay] 启动自检：开关已关，换回原始地址");
        if let Err(error) = detach_with(Some(database)) {
            log::warn!("[DSH-Relay] 启动自检恢复原始地址失败: {error}");
        }
        return;
    }

    refresh_targets();
}

/// 接管期间用户在 CC Switch 里改供应商地址：把用户填的地址记成原始地址，
/// 返回真正该写进 DSH 的中转地址。
///
/// 返回 `None` 表示「照常写原值」：未接管、地址为空、记账失败，或者调用方传进来的
/// 本来就是个中转地址（原生配置被同步回数据库后很常见，此时原始地址只能查账本）。
pub fn redirect_base_url(provider_id: &str, name: &str, desired_base_url: &str) -> Option<String> {
    let desired = desired_base_url.trim();
    let mut snapshot = read_snapshot();
    if !snapshot.attached {
        return None;
    }
    let relay_base_url = plan_redirect(&mut snapshot, provider_id, name, desired)?;
    if let Err(error) = write_snapshot(&snapshot) {
        // 记不住原始地址就别改：宁可这一次直连，也不能让退出时还原成错地址。
        log::warn!("[DSH-Relay] 记录 DSH 原始地址失败，本次不改写: {error}");
        return None;
    }
    refresh_targets();
    Some(relay_base_url)
}

/// `redirect_base_url` 的纯逻辑部分：更新账本，返回要写进 DSH 的中转地址。
fn plan_redirect(
    snapshot: &mut DshRelaySnapshot,
    provider_id: &str,
    name: &str,
    desired: &str,
) -> Option<String> {
    let desired = desired.trim();
    // 没有地址就说明这个供应商不该有 baseURL，别凭空塞一个。
    if desired.is_empty() {
        return None;
    }
    let origin = snapshot.base_url.as_deref()?.trim_end_matches('/');
    if origin.is_empty() {
        return None;
    }
    let relay_base_url = format!("{origin}/dsh/{provider_id}");
    let existing = snapshot
        .providers
        .iter()
        .position(|entry| entry.provider_id == provider_id);
    if desired == relay_base_url && existing.is_some() {
        // 保存的本来就是当前中转地址：账本里的原始地址不能被它覆盖。
        return Some(relay_base_url);
    }
    let original = if is_relay_url(desired) {
        // 旧端口的中转地址 / 从原生配置同步回来的值：原始地址只能查账本。
        snapshot
            .providers
            .iter()
            .find(|entry| entry.provider_id == provider_id)
            .and_then(|entry| entry.original_base_url.as_deref())
            .map(str::trim)
            .filter(|value| !value.is_empty() && !is_relay_url(value))
            .map(ToOwned::to_owned)?
    } else {
        desired.to_string()
    };

    match existing.map(|index| &mut snapshot.providers[index]) {
        Some(entry) => {
            entry.name = name.to_string();
            entry.original_base_url = Some(original);
            entry.relay_base_url = Some(relay_base_url.clone());
            entry.relayed = true;
        }
        None => snapshot.providers.push(DshRelayProvider {
            provider_id: provider_id.to_string(),
            name: name.to_string(),
            original_base_url: Some(original),
            relay_base_url: Some(relay_base_url.clone()),
            relayed: true,
        }),
    }
    Some(relay_base_url)
}

/// 一次待落盘的供应商地址修改：上游规范值、真正写进 DSH 的值，以及失败时恢复账本所需的旧快照。
#[derive(Debug, Clone, PartialEq)]
pub struct PreparedBaseUrl {
    /// 应保存进 CC Switch 数据库并展示给用户的原始上游地址。
    pub original: String,
    /// 应写进 DSH 原生配置的地址：接管期间是当前端口的中转地址，否则与 `original` 相同。
    pub live: String,
    previous: Option<DshRelaySnapshot>,
}

impl PreparedBaseUrl {
    /// DSH 原生文件写入或数据库提交失败时撤销账本更新，避免代理继续按一次未保存的修改转发。
    pub fn rollback_routing(&mut self) -> Result<(), String> {
        let Some(previous) = self.previous.clone() else {
            return Ok(());
        };
        write_snapshot(&previous)?;
        self.previous = None;
        refresh_targets();
        Ok(())
    }
}

/// 新增或编辑 DSH 供应商前准备地址：接管期间先登记原始地址，再返回应写入原生配置的中转地址。
///
/// 调用方必须先把 `original` 写进数据库行，把 `live` 写进 DSH；若随后任一步失败，应调用
/// [`PreparedBaseUrl::rollback_routing`]。这里不再把「登记失败」当作可忽略错误：接管时若悄悄
/// 写入直连地址会绕过代理，写入旧中转地址或把中转地址保存成上游则会污染配置。
///
/// 未接管时只做规范化和防污染校验，不改账本。
pub fn prepare_base_url_for_write(
    provider_id: &str,
    name: &str,
    desired_base_url: &str,
) -> Result<PreparedBaseUrl, String> {
    let desired = desired_base_url.trim();
    if desired.is_empty() {
        return Err("供应商 API 地址不能为空".to_string());
    }
    let previous = read_snapshot();
    if !previous.attached {
        if is_relay_url(desired) {
            return Err(format!(
                "供应商 `{provider_id}` 的地址是本机 DSH 中转地址，当前未接管，不能把它保存成上游地址；请填写供应商的原始 API 地址"
            ));
        }
        return Ok(PreparedBaseUrl {
            original: desired.to_string(),
            live: desired.to_string(),
            previous: None,
        });
    }

    let mut next = previous.clone();
    let live = plan_redirect(&mut next, provider_id, name, desired).ok_or_else(|| {
        format!(
            "DSH 中转已启用，但无法为供应商 `{provider_id}` 确定原始地址或当前中转地址，已取消保存"
        )
    })?;
    let original = next
        .providers
        .iter()
        .find(|entry| entry.provider_id == provider_id)
        .and_then(|entry| entry.original_base_url.as_deref())
        .and_then(direct_url)
        .ok_or_else(|| format!("DSH 中转账本里没有供应商 `{provider_id}` 可用的原始地址，已取消保存"))?;
    write_snapshot(&next).map_err(|error| format!("记录 DSH 原始地址失败，已取消保存：{error}"))?;
    refresh_targets();
    Ok(PreparedBaseUrl {
        original,
        live,
        previous: Some(previous),
    })
}

/// 供应商从 DSH 原生配置移除后，同时删除它的中转账本条目和内存转发目标。
/// 这样路由不会继续把请求转给一个用户已经删除的供应商；之后的 detach 也不会再尝试恢复它。
pub fn forget_provider_route(provider_id: &str) -> Result<(), String> {
    let mut snapshot = read_snapshot();
    let before = snapshot.providers.len();
    snapshot.providers.retain(|entry| entry.provider_id != provider_id);
    if snapshot.providers.len() == before {
        return Ok(());
    }
    write_snapshot(&snapshot)?;
    refresh_targets();
    Ok(())
}

async fn ensure_running(proxy_service: &ProxyService) -> Result<ProxyStatus, String> {
    let mut status = proxy_service.get_status().await?;
    if !status.running {
        log::info!("[DSH-Relay] 本地代理未运行，为接管 DSH 启动它");
        proxy_service.start().await?;
        status = proxy_service.get_status().await?;
    }
    if !status.running || status.port == 0 {
        return Err("本地代理没能启动，DSH 接管失败".to_string());
    }
    Ok(status)
}

/// 只改 baseURL，其余字段（含注释、其它条目）由 patch 层原样保留。
///
/// 上游把同一份供应商表写进 web/desktop（以及已存在的 headless/acp），所以这里逐份改写：
/// 只写其中一份会让跑在另一个 profile 里的 DSH 继续连原始地址。
fn write_base_url(
    provider_id: &str,
    source: NativeProviderSource,
    base_url: &str,
) -> Result<(), String> {
    let value = Value::String(base_url.to_string());
    let mut written = 0usize;
    let mut last_error: Option<String> = None;
    for path in relay_patch_paths() {
        if !path.is_file() {
            continue;
        }
        let result = match source {
            NativeProviderSource::DeepSeek => update_entry(
                &path,
                OFFICIAL_ENTRY_ID,
                OFFICIAL_ENTRY_NAME,
                |config| {
                    config.insert(BASE_URL_FIELD.to_string(), value.clone());
                    Ok(true)
                },
            ),
            NativeProviderSource::PiAi => update_entry(
                &path,
                PI_AI_ENTRY_ID,
                PI_AI_ENTRY_NAME,
                |config| {
                    let Some(providers) = config.get_mut("providers").and_then(Value::as_object_mut)
                    else {
                        // 这份 profile 里没有 providers 映射：不涉及这个供应商。
                        return Ok(false);
                    };
                    let Some(entry) = providers.get_mut(provider_id).and_then(Value::as_object_mut)
                    else {
                        return Ok(false);
                    };
                    entry.insert(BASE_URL_FIELD.to_string(), value.clone());
                    Ok(true)
                },
            ),
        };
        match result {
            Ok(true) => written += 1,
            Ok(false) => {}
            Err(error) => last_error = Some(error),
        }
    }
    if let Some(error) = &last_error {
        log::warn!("[DSH-Relay] 供应商 {provider_id} 在部分 DSH profile 里改写失败: {error}");
    }
    if written == 0 {
        return Err(last_error
            .unwrap_or_else(|| format!("DeepSeek Harness 的 patch 层里没有供应商 {provider_id}")));
    }
    Ok(())
}

/// 读-改-写单条 patch 条目：Harness 自己也写这个文件，所以每次都重新读，只替换 CC Switch
/// 拥有的子树。返回 false 表示这份 profile 里没有这条条目/供应商（跳过，不算失败）。
fn update_entry(
    path: &Path,
    entry_id: &str,
    entry_name: &str,
    mutate: impl FnOnce(&mut Map<String, Value>) -> Result<bool, AppError>,
) -> Result<bool, String> {
    let mut config = match read_entry_config(path, entry_id) {
        Ok(Some(Value::Object(map))) => map,
        Ok(Some(_)) => {
            return Err(format!(
                "DeepSeek Harness patch entry {entry_id} 不是 YAML 映射"
            ))
        }
        Ok(None) => return Ok(false),
        Err(error) => return Err(format!("读取 patch 条目 {entry_id} 失败: {error}")),
    };
    if !mutate(&mut config).map_err(|error| error.to_string())? {
        return Ok(false);
    }
    write_entry_config(path, entry_id, entry_name, &Value::Object(config))
        .map_err(|error| error.to_string())?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live_entry(
        provider_id: &str,
        name: &str,
        source: NativeProviderSource,
        base_url: Option<&str>,
    ) -> (String, LiveProvider) {
        (
            provider_id.to_string(),
            LiveProvider {
                name: name.to_string(),
                source,
                base_url: base_url.map(ToOwned::to_owned),
                api: Some("openai-completions".to_string()),
                api_key: Some("sk-test".to_string()),
            },
        )
    }

    fn entry(provider_id: &str, original: &str, relay: &str) -> DshRelayProvider {
        DshRelayProvider {
            provider_id: provider_id.to_string(),
            name: provider_id.to_string(),
            original_base_url: Some(original.to_string()),
            relay_base_url: Some(relay.to_string()),
            relayed: true,
        }
    }

    fn ledger(origin: &str, providers: Vec<DshRelayProvider>) -> DshRelaySnapshot {
        DshRelaySnapshot {
            attached: true,
            base_url: Some(origin.to_string()),
            providers,
        }
    }

    #[test]
    fn proxy_down_is_reported_and_repair_plans_a_start() {
        let live = vec![live_entry(
            "deepseek-official",
            "DeepSeek",
            NativeProviderSource::DeepSeek,
            Some("http://127.0.0.1:15721/dsh/deepseek-official"),
        )];
        let health = assess_health(true, true, false, None, &live, |_| true);
        assert_eq!(health.issues, vec![ISSUE_PROXY_DOWN]);
        assert_eq!(health.live_providers, 1);
        assert!(health.stale_providers.is_empty());
        assert_eq!(
            plan_repair(true, true, &health),
            vec![RelayRepairAction::StartProxy]
        );
    }

    #[test]
    fn port_mismatch_marks_the_provider_and_plans_a_reattach() {
        let live = vec![live_entry(
            "deepseek-official",
            "DeepSeek",
            NativeProviderSource::DeepSeek,
            Some("http://127.0.0.1:15721/dsh/deepseek-official"),
        )];
        let health = assess_health(true, true, true, Some(15722), &live, |_| true);
        assert_eq!(health.issues, vec![ISSUE_PORT_MISMATCH]);
        assert_eq!(health.stale_providers, vec!["deepseek-official"]);
        assert_eq!(
            plan_repair(true, true, &health),
            vec![RelayRepairAction::Attach]
        );
    }

    #[test]
    fn missing_relay_target_plans_a_reattach() {
        let live = vec![live_entry(
            "deepseek-official",
            "DeepSeek",
            NativeProviderSource::DeepSeek,
            Some("http://127.0.0.1:15721/dsh/deepseek-official"),
        )];
        let health = assess_health(true, true, true, Some(15721), &live, |_| false);
        assert_eq!(health.issues, vec![ISSUE_TARGET_MISSING]);
        assert_eq!(health.stale_providers, vec!["deepseek-official"]);
        assert_eq!(
            plan_repair(true, true, &health),
            vec![RelayRepairAction::Attach]
        );
    }

    #[test]
    fn disabled_relay_with_leftovers_is_orphaned_and_plans_a_detach() {
        let live = vec![live_entry(
            "deepseek-official",
            "DeepSeek",
            NativeProviderSource::DeepSeek,
            Some("http://127.0.0.1:15721/dsh/deepseek-official"),
        )];
        let health = assess_health(false, true, true, Some(15721), &live, |_| true);
        assert_eq!(health.issues, vec![ISSUE_ORPHANED_CONFIG]);
        assert!(health.stale_providers.is_empty());
        assert_eq!(
            plan_repair(true, false, &health),
            vec![RelayRepairAction::Detach]
        );
    }

    #[test]
    fn enabled_relay_without_attach_or_live_relays_is_ledger_missing() {
        let live = vec![live_entry(
            "deepseek-official",
            "DeepSeek",
            NativeProviderSource::DeepSeek,
            Some("https://api.deepseek.com/anthropic"),
        )];
        let health = assess_health(true, false, true, Some(15721), &live, |_| false);
        assert_eq!(health.issues, vec![ISSUE_LEDGER_MISSING]);
        assert_eq!(health.live_providers, 0);
        assert_eq!(
            plan_repair(true, true, &health),
            vec![RelayRepairAction::Attach]
        );
    }

    #[test]
    fn dry_run_never_plans_any_mutation() {
        let live = vec![live_entry(
            "deepseek-official",
            "DeepSeek",
            NativeProviderSource::DeepSeek,
            Some("http://127.0.0.1:15721/dsh/deepseek-official"),
        )];
        let scenarios = [
            assess_health(true, true, false, None, &live, |_| true),
            assess_health(true, true, true, Some(15722), &live, |_| true),
            assess_health(true, true, true, Some(15721), &live, |_| false),
            assess_health(false, true, true, Some(15721), &live, |_| true),
            assess_health(true, false, true, Some(15721), &live, |_| false),
        ];
        for health in scenarios {
            assert!(
                plan_repair(false, true, &health).is_empty(),
                "repair=false must not schedule proxy, ledger, or config writes"
            );
        }
    }

    #[test]
    fn health_serializes_with_camel_case_contract_fields() {
        let health = DshRelayHealth {
            enabled: true,
            attached: true,
            proxy_running: true,
            proxy_port: Some(15721),
            relay_base_url: Some("http://127.0.0.1:15721".to_string()),
            live_providers: 1,
            stale_providers: vec!["deepseek-official".to_string()],
            issues: vec![ISSUE_TARGET_MISSING.to_string()],
            repaired: vec![ISSUE_PROXY_DOWN.to_string()],
            ok: false,
        };
        let json = serde_json::to_value(health).expect("health is serializable");
        for field in [
            "enabled",
            "attached",
            "proxyRunning",
            "proxyPort",
            "relayBaseUrl",
            "liveProviders",
            "staleProviders",
            "issues",
            "repaired",
            "ok",
        ] {
            assert!(json.get(field).is_some(), "missing health field {field}");
        }
    }
    #[test]
    fn detects_relay_urls() {
        assert!(is_relay_url("http://127.0.0.1:15721/dsh/deepseek-official"));
        assert!(is_relay_url("http://localhost:15721/dsh/pi/v1"));
        assert!(is_relay_url("http://[::1]:15721/dsh/pi"));
        assert!(!is_relay_url("https://api.deepseek.com"));
        assert!(!is_relay_url("http://127.0.0.1:11434/v1"));
        // 上游自己的路径里带 /dsh/ 也不算中转
        assert!(!is_relay_url("https://example.com/dsh/deepseek-official"));
    }

    #[test]
    fn snapshot_serializes_to_frontend_shape() {
        let snapshot = ledger(
            "http://127.0.0.1:15721",
            vec![entry(
                "deepseek-official",
                "https://api.deepseek.com/anthropic",
                "http://127.0.0.1:15721/dsh/deepseek-official",
            )],
        );
        let json = serde_json::to_value(&snapshot).expect("snapshot is serializable");
        assert_eq!(json["attached"], Value::Bool(true));
        assert_eq!(json["baseUrl"], Value::from("http://127.0.0.1:15721"));
        assert_eq!(
            json["providers"][0]["originalBaseUrl"],
            Value::from("https://api.deepseek.com/anthropic")
        );
        assert_eq!(
            json["providers"][0]["relayBaseUrl"],
            Value::from("http://127.0.0.1:15721/dsh/deepseek-official")
        );
        assert_eq!(
            json["providers"][0]["providerId"],
            Value::from("deepseek-official")
        );
        assert_eq!(json["providers"][0]["relayed"], Value::Bool(true));
        assert_eq!(
            serde_json::from_value::<DshRelaySnapshot>(json).expect("round trip"),
            snapshot
        );
    }

    #[test]
    fn snapshot_tolerates_missing_fields() {
        let empty: DshRelaySnapshot = serde_json::from_str("{}").expect("empty object parses");
        assert!(!empty.attached);
        assert!(empty.base_url.is_none());
        assert!(empty.providers.is_empty());
        // 前端字段可空：缺 originalBaseUrl / relayBaseUrl 也要能解析
        let partial: DshRelaySnapshot =
            serde_json::from_str(r#"{"attached":true,"providers":[{"providerId":"x"}]}"#)
                .expect("partial provider parses");
        assert_eq!(partial.providers.len(), 1);
        assert!(partial.providers[0].original_base_url.is_none());
        assert!(partial.providers[0].relay_base_url.is_none());
        assert!(!partial.providers[0].relayed);
    }

    /// 每个供应商都是全量现状：接管的那条显示中转地址，没接管的显示原始地址。
    #[test]
    fn status_lists_every_live_provider() {
        let snapshot = ledger(
            "http://127.0.0.1:15721",
            vec![entry(
                "company",
                "https://gateway.example/v1",
                "http://127.0.0.1:15721/dsh/company",
            )],
        );
        let live = vec![
            live_entry(
                "company",
                "Company",
                NativeProviderSource::PiAi,
                Some("http://127.0.0.1:15721/dsh/company"),
            ),
            live_entry(
                "spare",
                "Spare",
                NativeProviderSource::PiAi,
                Some("https://spare.example/v1"),
            ),
            live_entry("no-url", "NoUrl", NativeProviderSource::PiAi, None),
        ];
        let status = build_status(&snapshot, &live);
        assert!(status.attached);
        assert_eq!(status.providers.len(), 3);

        let company = &status.providers[0];
        assert!(company.relayed);
        assert_eq!(
            company.original_base_url.as_deref(),
            Some("https://gateway.example/v1")
        );
        assert_eq!(
            company.relay_base_url.as_deref(),
            Some("http://127.0.0.1:15721/dsh/company")
        );

        let spare = &status.providers[1];
        assert!(!spare.relayed);
        assert_eq!(
            spare.original_base_url.as_deref(),
            Some("https://spare.example/v1")
        );
        assert!(spare.relay_base_url.is_none());

        let no_url = &status.providers[2];
        assert!(!no_url.relayed);
        assert!(no_url.original_base_url.is_none());

        // 账本空着但文件里还是中转地址：状态必须照实说「在走中转」，
        // 否则界面会显示直连、退出时也不会去还原（老版本就是这么把地址丢在死端口上的）。
        let detached = build_status(&DshRelaySnapshot::default(), &live);
        assert!(detached.attached);
        assert!(detached.providers[0].relayed);
        assert_eq!(
            detached.base_url.as_deref(),
            Some("http://127.0.0.1:15721"),
            "文件里认得出中转地址时，状态要能给出当前端口"
        );
        assert!(!detached.providers[1].relayed);
        assert!(!detached.providers[2].relayed);
    }

    /// 判定只看「回环 + `/dsh/`」，端口变了也照样认出来。
    #[test]
    fn detects_relay_urls_on_any_port() {
        assert!(is_relay_url("http://127.0.0.1:18888/dsh/company"));
        assert!(is_relay_url("http://127.0.0.1:1/dsh/company"));
        assert!(!is_relay_url("http://127.0.0.1:18888/v1"));
    }

    /// 重复接管（同一端口）不能把中转地址记成原始地址。
    #[test]
    fn plan_attach_keeps_the_recorded_original_on_repeated_attach() {
        let previous = ledger(
            "http://127.0.0.1:15721",
            vec![entry(
                "company",
                "https://gateway.example/v1",
                "http://127.0.0.1:15721/dsh/company",
            )],
        );
        let live = vec![live_entry(
            "company",
            "Company",
            NativeProviderSource::PiAi,
            Some("http://127.0.0.1:15721/dsh/company"),
        )];
        let no_lookup = |_: &str, _: NativeProviderSource| None;
        let plans = plan_attach(&previous, "http://127.0.0.1:15721", &live, no_lookup);
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].original_base_url, "https://gateway.example/v1");
        assert_eq!(
            plans[0].relay_base_url,
            "http://127.0.0.1:15721/dsh/company"
        );

        // 换端口再接管一次：原始地址依然是用户当初填的那个
        let plans = plan_attach(&previous, "http://127.0.0.1:18888/", &live, no_lookup);
        assert_eq!(plans[0].original_base_url, "https://gateway.example/v1");
        assert_eq!(
            plans[0].relay_base_url,
            "http://127.0.0.1:18888/dsh/company"
        );
    }

    /// 直接地址照原样记；已经挂着中转地址却没账本的，宁可不接管。
    #[test]
    fn plan_attach_records_direct_addresses_and_skips_unrecoverable() {
        let live = vec![
            live_entry(
                "company",
                "Company",
                NativeProviderSource::PiAi,
                Some("https://gateway.example/v1"),
            ),
            live_entry("no-url", "NoUrl", NativeProviderSource::PiAi, None),
            live_entry(
                "orphan",
                "Orphan",
                NativeProviderSource::PiAi,
                Some("http://127.0.0.1:15721/dsh/orphan"),
            ),
        ];
        let plans = plan_attach(
            &DshRelaySnapshot::default(),
            "http://127.0.0.1:15721",
            &live,
            |_, _| None,
        );
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].provider_id, "company");
        assert_eq!(plans[0].original_base_url, "https://gateway.example/v1");
    }

    /// 账本丢了、地址还在中转：靠数据库/备份里的原始地址照样能接管（线上真实出现过）。
    #[test]
    fn plan_attach_falls_back_to_the_resolver_when_the_ledger_is_gone() {
        let live = vec![
            live_entry(
                "company",
                "Company",
                NativeProviderSource::PiAi,
                Some("http://127.0.0.1:15721/dsh/company"),
            ),
            live_entry(
                "unknown",
                "Unknown",
                NativeProviderSource::PiAi,
                Some("http://127.0.0.1:15721/dsh/unknown"),
            ),
        ];
        let plans = plan_attach(
            &DshRelaySnapshot::default(),
            "http://127.0.0.1:15721",
            &live,
            |provider_id, _| {
                (provider_id == "company").then(|| "https://gateway.example/v1".to_string())
            },
        );
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].provider_id, "company");
        assert_eq!(plans[0].original_base_url, "https://gateway.example/v1");
        // 一个来源都查不到的那个坚决不记：记错等于把死端口存成原始地址
        assert!(plans.iter().all(|plan| plan.provider_id != "unknown"));
    }

    /// 恢复只看「当前是不是中转地址」：端口对不上、账本里没这一条，该恢复还是要恢复。
    #[test]
    fn plan_restore_ignores_stale_ports_and_direct_edits() {
        let snapshot = ledger(
            "http://127.0.0.1:15721",
            vec![
                // 账本里记的是 15721，文件里已经是 18888：上一版会因此跳过
                entry(
                    "stale-port",
                    "https://stale.example/v1",
                    "http://127.0.0.1:15721/dsh/stale-port",
                ),
                // 用户手改成了别的直连地址：不能覆盖
                entry(
                    "edited",
                    "https://edited.example/v1",
                    "http://127.0.0.1:15721/dsh/edited",
                ),
            ],
        );
        let live = vec![
            live_entry(
                "stale-port",
                "Stale",
                NativeProviderSource::PiAi,
                Some("http://127.0.0.1:18888/dsh/stale-port"),
            ),
            live_entry(
                "edited",
                "Edited",
                NativeProviderSource::PiAi,
                Some("https://other.example/v1"),
            ),
            // 账本里没有这一条，地址却在走中转：靠数据库/备份兜底
            live_entry(
                "orphan",
                "Orphan",
                NativeProviderSource::PiAi,
                Some("http://127.0.0.1:15721/dsh/orphan"),
            ),
            live_entry(
                "unknown",
                "Unknown",
                NativeProviderSource::PiAi,
                Some("http://127.0.0.1:15721/dsh/unknown"),
            ),
            live_entry(
                "direct",
                "Direct",
                NativeProviderSource::PiAi,
                Some("https://direct.example/v1"),
            ),
        ];

        let plan = plan_restore(&snapshot, &live, |provider_id, _| {
            (provider_id == "orphan").then(|| "https://orphan-db.example/v1".to_string())
        });

        let ids: Vec<&str> = plan
            .items
            .iter()
            .map(|item| item.provider_id.as_str())
            .collect();
        assert_eq!(ids, vec!["stale-port", "orphan"]);
        assert_eq!(plan.items[0].original_base_url, "https://stale.example/v1");
        assert_eq!(
            plan.items[1].original_base_url,
            "https://orphan-db.example/v1"
        );
        // 哪都查不到的那个留在 unknown 里，绝不清账本
        assert_eq!(plan.unknown.len(), 1);
        assert_eq!(plan.unknown[0].provider_id, "unknown");
        assert_eq!(
            plan.unknown[0].relay_base_url.as_deref(),
            Some("http://127.0.0.1:15721/dsh/unknown")
        );
    }

    /// 第一轮写失败、第二轮成功：以文件回读为准，不能报 leftovers。
    #[test]
    fn run_restore_retries_until_the_file_stops_pointing_at_the_relay() {
        let mut snapshot = ledger(
            "http://127.0.0.1:15721",
            vec![entry(
                "company",
                "https://gateway.example/v1",
                "http://127.0.0.1:15721/dsh/company",
            )],
        );
        snapshot.providers[0].relay_base_url = None;
        let live = vec![live_entry(
            "company",
            "Company",
            NativeProviderSource::PiAi,
            Some("http://127.0.0.1:15721/dsh/company"),
        )];
        let plan = plan_restore(&snapshot, &live, |_, _| None);
        assert_eq!(plan.items.len(), 1);

        let attempts = std::cell::Cell::new(0);
        let reads = std::cell::Cell::new(0);
        let (restored, leftovers) = run_restore(
            plan,
            |provider_id, _, base_url| {
                attempts.set(attempts.get() + 1);
                assert_eq!(provider_id, "company");
                assert_eq!(base_url, "https://gateway.example/v1");
                // 第一轮：写到一半失败（模拟 1175）
                if attempts.get() == 1 {
                    return Err("原子替换失败: os error 1175".to_string());
                }
                Ok(())
            },
            || {
                reads.set(reads.get() + 1);
                let current = if attempts.get() >= 2 {
                    "https://gateway.example/v1"
                } else {
                    "http://127.0.0.1:15721/dsh/company"
                };
                Ok(vec![live_entry(
                    "company",
                    "Company",
                    NativeProviderSource::PiAi,
                    Some(current),
                )])
            },
        );

        assert_eq!(restored, 1);
        assert!(leftovers.is_empty());
        assert_eq!(attempts.get(), 2);
        assert_eq!(reads.get(), 2);
    }

    /// 一直写不回去：条目作为 leftover 交回调用方，账本保持 attached 等下次重试。
    #[test]
    fn run_restore_keeps_persistent_failures_as_leftovers() {
        let live = vec![live_entry(
            "company",
            "Company",
            NativeProviderSource::PiAi,
            Some("http://127.0.0.1:15721/dsh/company"),
        )];
        let snapshot = ledger(
            "http://127.0.0.1:15721",
            vec![entry(
                "company",
                "https://gateway.example/v1",
                "http://127.0.0.1:15721/dsh/company",
            )],
        );
        let plan = plan_restore(&snapshot, &live, |_, _| None);
        let (restored, leftovers) = run_restore(
            plan,
            |_, _, _| Err("原子替换失败: os error 1175".to_string()),
            || Ok(live.clone()),
        );

        assert_eq!(restored, 0);
        assert_eq!(leftovers.len(), 1);
        assert_eq!(leftovers[0].provider_id, "company");
        assert!(leftovers[0].relayed);
        assert_eq!(
            leftovers[0].original_base_url.as_deref(),
            Some("https://gateway.example/v1")
        );
    }

    /// 账本空了但文件里还是中转地址：状态必须照实说「在走中转」，并给出代理端口。
    #[test]
    fn build_status_reports_relay_state_from_the_live_file() {
        let live = vec![live_entry(
            "company",
            "Company",
            NativeProviderSource::PiAi,
            Some("http://127.0.0.1:15721/dsh/company"),
        )];
        let status = build_status(&DshRelaySnapshot::default(), &live);
        assert!(status.attached, "文件里还有中转地址就必须显示接管中");
        assert_eq!(status.base_url.as_deref(), Some("http://127.0.0.1:15721"));
        assert!(status.providers[0].relayed);
        assert!(status.providers[0].original_base_url.is_none());
    }

    /// 接管期间改地址：用户填的记成原始地址，实际写进 DSH 的是中转地址。
    #[test]
    fn plan_redirect_records_the_user_address_and_returns_the_relay_url() {
        let mut snapshot = ledger(
            "http://127.0.0.1:15721",
            vec![entry(
                "company",
                "https://gateway.example/v1",
                "http://127.0.0.1:15721/dsh/company",
            )],
        );
        let relay = plan_redirect(
            &mut snapshot,
            "company",
            "Company",
            "  https://gateway2.example/v1  ",
        );
        assert_eq!(relay.as_deref(), Some("http://127.0.0.1:15721/dsh/company"));
        assert_eq!(
            snapshot.providers[0].original_base_url.as_deref(),
            Some("https://gateway2.example/v1")
        );
        assert_eq!(snapshot.providers.len(), 1);
    }

    /// 保存的本来就是中转地址（原生配置同步回数据库后的常见情况）：原始地址必须保留。
    #[test]
    fn plan_redirect_never_overwrites_the_original_with_a_relay_url() {
        let mut snapshot = ledger(
            "http://127.0.0.1:15721",
            vec![entry(
                "company",
                "https://gateway.example/v1",
                "http://127.0.0.1:15721/dsh/company",
            )],
        );
        // 旧端口的中转地址
        let relay = plan_redirect(
            &mut snapshot,
            "company",
            "Company",
            "http://127.0.0.1:9999/dsh/company",
        );
        assert_eq!(relay.as_deref(), Some("http://127.0.0.1:15721/dsh/company"));
        assert_eq!(
            snapshot.providers[0].original_base_url.as_deref(),
            Some("https://gateway.example/v1")
        );
        // 当前端口的中转地址：同样不能覆盖
        plan_redirect(
            &mut snapshot,
            "company",
            "Company",
            "http://127.0.0.1:15721/dsh/company",
        );
        assert_eq!(
            snapshot.providers[0].original_base_url.as_deref(),
            Some("https://gateway.example/v1")
        );
    }

    /// 未接管 / 没有地址 / 没记录可查：一律不动，调用方照常写原值。
    #[test]
    fn plan_redirect_bails_out_when_it_cannot_be_trusted() {
        let mut detached = DshRelaySnapshot::default();
        assert!(plan_redirect(
            &mut detached,
            "company",
            "Company",
            "https://gateway.example/v1"
        )
        .is_none());

        let mut snapshot = ledger("http://127.0.0.1:15721", Vec::new());
        // 空地址：不凭空造 baseURL
        assert!(plan_redirect(&mut snapshot, "company", "Company", "   ").is_none());
        // 中转地址但账本里没有它：还原不了，别接管
        assert!(plan_redirect(
            &mut snapshot,
            "company",
            "Company",
            "http://127.0.0.1:15721/dsh/company"
        )
        .is_none());
        assert!(snapshot.providers.is_empty());

        // 新供应商：账本里补一条
        let relay = plan_redirect(&mut snapshot, "fresh", "Fresh", "https://fresh.example/v1");
        assert_eq!(relay.as_deref(), Some("http://127.0.0.1:15721/dsh/fresh"));
        assert_eq!(snapshot.providers.len(), 1);
        assert_eq!(
            snapshot.providers[0].original_base_url.as_deref(),
            Some("https://fresh.example/v1")
        );
    }
}
