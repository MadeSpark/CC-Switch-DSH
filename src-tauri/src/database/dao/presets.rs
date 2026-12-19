//! MCP / Skill 资产预设数据访问对象
//!
//! 提供 asset_presets 表的 CRUD 操作。item_ids 在库里以 JSON 数组文本存储。

use crate::database::{lock_conn, Database};
use crate::error::AppError;
use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};

/// 数据库中的 item_ids 是 JSON 数组文本；旧数据或脏数据一律降级为空列表。
fn parse_item_ids(raw: Option<&str>) -> Vec<String> {
    raw.and_then(|text| serde_json::from_str::<Vec<String>>(text).ok())
        .unwrap_or_default()
}

fn item_ids_to_json(item_ids: &[String]) -> String {
    serde_json::to_string(item_ids).unwrap_or_else(|_| "[]".to_string())
}

/// 资产预设（MCP / Skill 条目的 id 快照）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetPreset {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub item_ids: Vec<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

const ASSET_PRESET_SELECT: &str =
    "SELECT id, kind, name, item_ids, created_at, updated_at FROM asset_presets";

fn row_to_asset_preset(row: &Row<'_>) -> rusqlite::Result<AssetPreset> {
    Ok(AssetPreset {
        id: row.get(0)?,
        kind: row.get(1)?,
        name: row.get(2)?,
        item_ids: parse_item_ids(row.get::<_, Option<String>>(3)?.as_deref()),
        created_at: row.get(4)?,
        updated_at: row.get(5)?,
    })
}

impl Database {
    /// 获取预设列表；kind 为 Some 时只返回该类型，按 name 排序。
    pub fn get_asset_presets(&self, kind: Option<&str>) -> Result<Vec<AssetPreset>, AppError> {
        let conn = lock_conn!(self.conn);
        let sql = match kind {
            Some(_) => format!("{ASSET_PRESET_SELECT} WHERE kind = ?1 ORDER BY name ASC, id ASC"),
            None => format!("{ASSET_PRESET_SELECT} ORDER BY name ASC, id ASC"),
        };
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| AppError::Database(e.to_string()))?;

        let preset_iter = match kind {
            Some(k) => stmt
                .query_map(params![k], row_to_asset_preset)
                .map_err(|e| AppError::Database(e.to_string()))?,
            None => stmt
                .query_map([], row_to_asset_preset)
                .map_err(|e| AppError::Database(e.to_string()))?,
        };

        let mut presets = Vec::new();
        for preset_res in preset_iter {
            let preset = preset_res.map_err(|e| AppError::Database(e.to_string()))?;
            presets.push(preset);
        }
        Ok(presets)
    }

    /// 获取单个预设
    pub fn get_asset_preset(&self, id: &str) -> Result<Option<AssetPreset>, AppError> {
        let conn = lock_conn!(self.conn);
        conn.query_row(
            &format!("{ASSET_PRESET_SELECT} WHERE id = ?1"),
            params![id],
            row_to_asset_preset,
        )
        .optional()
        .map_err(|e| AppError::Database(e.to_string()))
    }

    /// 新建或更新预设（ON CONFLICT(id) 只更新 name/item_ids/updated_at，保留 created_at）
    pub fn save_asset_preset(&self, preset: &AssetPreset) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "INSERT INTO asset_presets (id, kind, name, item_ids, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                item_ids = excluded.item_ids,
                updated_at = excluded.updated_at",
            params![
                preset.id,
                preset.kind,
                preset.name,
                item_ids_to_json(&preset.item_ids),
                preset.created_at,
                preset.updated_at,
            ],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    /// 删除预设，返回是否真的删了一行
    pub fn delete_asset_preset(&self, id: &str) -> Result<bool, AppError> {
        let conn = lock_conn!(self.conn);
        let affected = conn
            .execute("DELETE FROM asset_presets WHERE id = ?1", params![id])
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(affected > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_preset(id: &str, kind: &str, name: &str) -> AssetPreset {
        AssetPreset {
            id: id.to_string(),
            kind: kind.to_string(),
            name: name.to_string(),
            item_ids: vec!["item-1".to_string(), "item-2".to_string()],
            created_at: 1,
            updated_at: 1,
        }
    }

    #[test]
    fn preset_save_get_rename_delete_roundtrip() {
        let db = Database::memory().expect("create memory db");

        db.save_asset_preset(&test_preset("preset-1", "mcp", "Work"))
            .expect("save preset");
        db.save_asset_preset(&test_preset("preset-2", "skill", "Study"))
            .expect("save preset");

        let all = db.get_asset_presets(None).expect("list presets");
        assert_eq!(all.len(), 2);

        let loaded = db.get_asset_preset("preset-1").expect("get preset");
        assert_eq!(loaded.as_ref().map(|p| p.name.as_str()), Some("Work"));
        let mut renamed = loaded.expect("preset exists");
        renamed.name = "Work Plus".to_string();
        renamed.updated_at = 2;
        db.save_asset_preset(&renamed).expect("rename preset");

        let reloaded = db
            .get_asset_preset("preset-1")
            .expect("reload preset")
            .expect("preset exists");
        assert_eq!(reloaded.name, "Work Plus");
        assert_eq!(reloaded.item_ids, vec!["item-1", "item-2"]);
        // ON CONFLICT DO UPDATE 不覆盖 created_at
        assert_eq!(reloaded.created_at, 1);
        assert_eq!(reloaded.updated_at, 2);

        assert!(db.delete_asset_preset("preset-1").expect("delete preset"));
        assert!(!db.delete_asset_preset("preset-1").expect("delete again"));
        assert!(db
            .get_asset_preset("preset-1")
            .expect("get deleted")
            .is_none());
        assert_eq!(
            db.get_asset_presets(None).expect("list after delete").len(),
            1
        );
    }

    #[test]
    fn preset_kind_filter_and_name_order() {
        let db = Database::memory().expect("create memory db");

        db.save_asset_preset(&test_preset("mcp-1", "mcp", "Alpha"))
            .expect("save mcp");
        db.save_asset_preset(&test_preset("skill-1", "skill", "Beta"))
            .expect("save skill");
        db.save_asset_preset(&test_preset("mcp-2", "mcp", "Gamma"))
            .expect("save mcp");

        let mcp = db.get_asset_presets(Some("mcp")).expect("list mcp");
        let skill = db.get_asset_presets(Some("skill")).expect("list skill");
        let all = db.get_asset_presets(None).expect("list all");

        assert_eq!(mcp.len(), 2);
        assert!(mcp.iter().all(|p| p.kind == "mcp"));
        // 按 name 排序
        assert_eq!(mcp[0].name, "Alpha");
        assert_eq!(mcp[1].name, "Gamma");
        assert_eq!(skill.len(), 1);
        assert_eq!(skill[0].id, "skill-1");
        assert_eq!(all.len(), 3);
    }

    #[test]
    fn preset_invalid_item_ids_fallback_to_empty() {
        let db = Database::memory().expect("create memory db");
        {
            // lock_conn! 宏内部使用 `?`，不能在返回 () 的测试函数里使用，
            // 这里直接拿 pub(crate) 的 conn 字段。
            let conn = db.conn.lock().expect("lock conn");
            conn.execute(
                "INSERT INTO asset_presets (id, kind, name, item_ids, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, 0, 0)",
                params!["bad-1", "mcp", "Bad", "not json"],
            )
            .expect("seed bad row");
        }
        let preset = db
            .get_asset_preset("bad-1")
            .expect("get bad")
            .expect("preset exists");
        assert!(preset.item_ids.is_empty());
    }
}
