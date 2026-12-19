//! 模型预设（命名预设 + 通用参数模板）的持久化。
//!
//! 旧实现把这块放在 settings.json 的 `modelPresets` 键里（`AppSettings` 的一个字段）。
//! 上游 4.0.52 的 `AppSettings` 没有这个字段，而「保存设置」是整份结构体反序列化后写回，
//! 认不出的键会被丢掉——预设若继续放在 settings.json 里，用户改一次别的设置就没了。
//! 所以这里单独存一份 `<配置目录>/model-presets.json`：
//!
//! * 序列化形状与旧版 settings.json 里的 `modelPresets` 完全一致（camelCase、同样的字段与
//!   默认值）；选择性导出文件里的 `modelPresets` 段也沿用这个形状，导入旧文件照常识别。
//! * 首次读取时如果独立文件还不存在，会从仍然带着旧数据的 settings.json 里读一次
//!   `modelPresets`（只读，不回写 settings.json），旧设备上的预设不会丢。
//! * 写盘用原子写（临时文件 + 改名），并持一把文件锁，并发保存不会互相覆盖。

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::AppError;

/// 预设在配置目录下的独立文件。
const MODEL_PRESETS_FILE_NAME: &str = "model-presets.json";
/// 旧版把预设存进 settings.json 时用的键。
const LEGACY_SETTINGS_KEY: &str = "modelPresets";

static MODEL_PRESETS_FILE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn file_lock() -> &'static Mutex<()> {
    MODEL_PRESETS_FILE_LOCK.get_or_init(|| Mutex::new(()))
}

fn presets_file_path() -> PathBuf {
    crate::config::get_app_config_dir().join(MODEL_PRESETS_FILE_NAME)
}

/// 参数模板，可套用到新模型，也用作通用默认值。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelPresetParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra_params: BTreeMap<String, Value>,
}

/// 一个命名模型预设。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelPreset {
    pub id: String,
    pub name: String,
    pub model_id: String,
    #[serde(flatten)]
    pub params: ModelPresetParams,
}

/// 所有命名预设，外加一个可直接套用的通用参数模板。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelPresetSettings {
    #[serde(default)]
    pub presets: Vec<ModelPreset>,
    #[serde(default)]
    pub generic: ModelPresetParams,
}

/// 读预设。独立文件还不存在时退回读 settings.json 里的旧字段；
/// 读失败只记日志并当成空预设，不阻塞调用方（覆盖旧版 `unwrap_or_default` 的语义）。
pub fn get_model_presets() -> ModelPresetSettings {
    let _guard = crate::sync_utils::lock_file_operation(file_lock());
    match read_unlocked() {
        Ok(presets) => presets,
        Err(error) => {
            log::warn!("读取模型预设失败，本次按空预设处理: {error}");
            ModelPresetSettings::default()
        }
    }
}

/// 写预设并返回落盘后读回的值（与旧版 `save_model_presets` 的返回语义一致）。
pub fn save_model_presets(presets: ModelPresetSettings) -> Result<ModelPresetSettings, AppError> {
    let _guard = crate::sync_utils::lock_file_operation(file_lock());
    let path = presets_file_path();
    let mut data = serde_json::to_vec_pretty(&presets)
        .map_err(|error| AppError::Config(format!("序列化模型预设失败: {error}")))?;
    data.push(b'\n');
    crate::config::atomic_write_private(&path, &data)?;
    read_unlocked()
}

fn read_unlocked() -> Result<ModelPresetSettings, AppError> {
    let path = presets_file_path();
    match std::fs::read_to_string(&path) {
        Ok(content) => serde_json::from_str(&content).map_err(|error| AppError::json(&path, error)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => legacy_presets_from_settings(),
        Err(error) => Err(AppError::io(&path, error)),
    }
}

/// 从旧版 settings.json 的 `modelPresets` 键读一次。文件不在、解析不了或没有这个键都算空预设。
fn legacy_presets_from_settings() -> Result<ModelPresetSettings, AppError> {
    let path = crate::config::get_app_config_dir().join("settings.json");
    let content = match std::fs::read_to_string(&path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ModelPresetSettings::default());
        }
        Err(error) => return Err(AppError::io(&path, error)),
    };
    // 记事本会写 UTF-8 BOM，serde_json 不认它。
    let text = content.as_str();
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let parsed: Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(error) => {
            log::warn!("旧设置文件无法解析，忽略其中的模型预设 ({}): {error}", path.display());
            return Ok(ModelPresetSettings::default());
        }
    };
    match parsed.get(LEGACY_SETTINGS_KEY) {
        Some(value) if !value.is_null() => serde_json::from_value(value.clone()).map_err(|error| {
            AppError::Config(format!("旧设置里的模型预设格式无效: {error}"))
        }),
        _ => Ok(ModelPresetSettings::default()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_temp_config_dir(test: impl FnOnce(&std::path::Path)) {
        use std::sync::Mutex;

        static ENV_LOCK: Mutex<()> = Mutex::new(());
        let _guard = ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let temp = tempfile::tempdir().unwrap();
        let previous = std::env::var_os("CC_SWITCH_TEST_HOME");
        std::env::set_var("CC_SWITCH_TEST_HOME", temp.path());

        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| test(temp.path())));

        match previous {
            Some(value) => std::env::set_var("CC_SWITCH_TEST_HOME", value),
            None => std::env::remove_var("CC_SWITCH_TEST_HOME"),
        }
        if let Err(payload) = outcome {
            std::panic::resume_unwind(payload);
        }
    }

    #[test]
    #[serial_test::serial]
    fn presets_round_trip_through_own_file() {
        with_temp_config_dir(|_| {
            assert_eq!(get_model_presets(), ModelPresetSettings::default());
            let settings = ModelPresetSettings {
                presets: vec![ModelPreset {
                    id: "p1".to_string(),
                    name: "Fast".to_string(),
                    model_id: "model-a".to_string(),
                    params: ModelPresetParams {
                        temperature: Some(0.2),
                        ..ModelPresetParams::default()
                    },
                }],
                generic: ModelPresetParams {
                    reasoning_effort: Some("high".to_string()),
                    ..ModelPresetParams::default()
                },
            };
            let saved = save_model_presets(settings.clone()).unwrap();
            assert_eq!(saved, settings);
            assert_eq!(get_model_presets(), settings);
            // 存成独立文件，settings.json 不参与。
            let file = crate::config::get_app_config_dir().join(MODEL_PRESETS_FILE_NAME);
            assert!(file.exists());
        });
    }

    #[test]
    #[serial_test::serial]
    fn legacy_settings_presets_are_read_until_own_file_exists() {
        with_temp_config_dir(|_| {
            let dir = crate::config::get_app_config_dir();
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("settings.json"),
                serde_json::to_vec_pretty(&serde_json::json!({
                    "theme": "dark",
                    "modelPresets": {
                        "presets": [{
                            "id": "legacy",
                            "name": "Legacy",
                            "modelId": "model-legacy",
                            "temperature": 0.5
                        }],
                        "generic": { "maxOutputTokens": 4096 }
                    }
                }))
                .unwrap(),
            )
            .unwrap();

            let loaded = get_model_presets();
            assert_eq!(loaded.presets.len(), 1);
            assert_eq!(loaded.presets[0].id, "legacy");
            assert_eq!(loaded.presets[0].params.temperature, Some(0.5));
            assert_eq!(loaded.generic.max_output_tokens, Some(4096));

            // 一旦写过独立文件，后续读取不再看 settings.json。
            save_model_presets(ModelPresetSettings::default()).unwrap();
            assert_eq!(get_model_presets(), ModelPresetSettings::default());
        });
    }
}
