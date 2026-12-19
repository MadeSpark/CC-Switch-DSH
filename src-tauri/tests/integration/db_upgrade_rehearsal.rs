//! 真实数据库升级彩排：把用户库副本升到当前 schema，验证迁移成功且数据仍可读。
//!
//! 只在设置 `CCS_REHEARSAL_DB` 指向一个真实 `cc-switch.db` 副本时运行；
//! 未设置时直接跳过，避免进入常规门禁。

use cc_switch_lib::{AppType, Database};

use crate::support::ensure_test_home;

fn rehearsal_db() -> Option<std::path::PathBuf> {
    let raw = std::env::var_os("CCS_REHEARSAL_DB")?;
    let path = std::path::PathBuf::from(raw);
    if path.is_file() {
        Some(path)
    } else {
        panic!("CCS_REHEARSAL_DB 指向的文件不存在: {}", path.display());
    }
}

fn count_rows(db: &Database) -> (usize, usize, usize) {
    let providers = AppType::all()
        .map(|app| db.get_all_providers(&app).map(|m| m.len()).unwrap_or(0))
        .sum();
    let mcp = db.get_all_mcp_servers().map(|m| m.len()).unwrap_or(0);
    let skills = db.get_all_installed_skills().map(|m| m.len()).unwrap_or(0);
    (providers, mcp, skills)
}

#[test]
fn real_database_upgrades_and_stays_readable() {
    let Some(source) = rehearsal_db() else {
        eprintln!("跳过：未设置 CCS_REHEARSAL_DB");
        return;
    };
    let home = ensure_test_home();
    let data_dir = home.join(".cc-switch");
    std::fs::create_dir_all(&data_dir).expect("create data dir");
    let target = data_dir.join("cc-switch.db");
    std::fs::copy(&source, &target).expect("copy rehearsal db");
    let source_len = std::fs::metadata(&source).expect("stat source").len();

    let db = Database::init().expect("migrate rehearsal db");
    let (providers, mcp, skills) = count_rows(&db);
    let schema = rusqlite::Connection::open(&target).expect("open migrated rehearsal db");
    let user_version: i32 = schema
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("read migrated user_version");
    assert_eq!(user_version, 33, "迁移后数据库版本不是当前 schema");
    for table in ["custom_apps", "asset_presets"] {
        let exists: i64 = schema
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                [table],
                |row| row.get(0),
            )
            .expect("check migrated table");
        assert_eq!(exists, 1, "迁移后缺少表 {table}");
    }
    drop(schema);
    eprintln!(
        "迁移完成：providers={providers} mcp={mcp} skills={skills}（源库 {source_len} 字节）"
    );

    // 每个应用都必须能读出自己的供应商集合；本机新增的 Trae CN 也要能读。
    for app in AppType::all() {
        db.get_all_providers(&app)
            .unwrap_or_else(|e| panic!("读取 {} 的供应商失败: {e}", app));
    }
    db.get_all_mcp_servers().expect("read mcp servers");
    db.get_all_installed_skills().expect("read skills");

    // 迁移前后行数比对：允许相等（迁移只加列/建表），行数变少说明有数据丢失。
    if let Some(expected) = std::env::var_os("CCS_EXPECT_PROVIDERS") {
        let expected: usize = expected.to_string_lossy().parse().expect("CCS_EXPECT_PROVIDERS");
        assert_eq!(providers, expected, "供应商行数与迁移前不一致");
    }
    if let Some(expected) = std::env::var_os("CCS_EXPECT_MCP") {
        let expected: usize = expected.to_string_lossy().parse().expect("CCS_EXPECT_MCP");
        assert_eq!(mcp, expected, "MCP 行数与迁移前不一致");
    }
    if let Some(expected) = std::env::var_os("CCS_EXPECT_SKILLS") {
        let expected: usize = expected.to_string_lossy().parse().expect("CCS_EXPECT_SKILLS");
        assert_eq!(skills, expected, "技能行数与迁移前不一致");
    }

    // 迁移前备份必须落盘（v21 → v33 属于跨版本升级）。
    let backup_dir = data_dir.join("backups");
    let backups = std::fs::read_dir(&backup_dir)
        .map(|entries| entries.filter_map(Result::ok).count())
        .unwrap_or(0);
    assert!(
        backups > 0,
        "跨版本迁移没有生成备份：{}",
        backup_dir.display()
    );
}
