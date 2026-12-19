//! DeepSeek Harness（DSH）会话日志用量导入。
//!
//! DSH 把每个会话写成
//! `$DSH_HOME/sessions/<项目目录>/<会话目录>/session.v4.jsonl.zstd`
//! （关闭压缩时是 `session.v4.jsonl`）。`.zstd` 文件是一串首尾相接、各自独立
//! 可解的 zstd 帧：每追加一个事件批次就追加一帧，所以不能整文件一次解压，
//! 必须逐帧解码，并容忍末尾那一帧只写了一半。
//!
//! 一次模型调用的用量挂在 `assistant/message` 事件上：
//!
//! ```json
//! {"type":"assistant/message","time":1792746645334,"data":{
//!   "turn":1,"step":1,
//!   "message":{"id":"...","source":{"kind":"model","provider":"deepseek-account","model":"deepseek-flash"}},
//!   "usage":{"inputTokens":1895,"outputTokens":561,"cacheReadTokens":8704,"cacheWriteTokens":0,"totalTokens":11160},
//!   "stream":[...]}}
//! ```
//!
//! `inputTokens` 是**不含缓存**的新增输入（DSH 的三种 token 互不重叠，
//! `totalTokens = input + output + cacheRead + cacheWrite`），所以按 fresh-input
//! 语义入库。耗时用 `step/start` 到 `assistant/message` 的时间差估算，首字时间
//! 取 `stream` 里最早的一块时间戳。
//!
//! `/compact` 和自动压缩另发一次模型请求，不产生 `assistant/message`，用量挂在
//! `compaction/summary` 上，口径相同，模型和路由直接写在 `data` 里：
//!
//! ```json
//! {"type":"compaction/summary","time":1792746645334,"data":{
//!   "compactionId":"...","provider":"deepseek-account","model":"deepseek-flash",
//!   "usage":{"inputTokens":1895,"outputTokens":561,"cacheReadTokens":8704},
//!   "summary":[...]}}
//! ```
//!
//! `message.source.provider`（`assistant/message`）和 `data.provider`（`compaction/summary`）
//! 记的是 DSH 实际选中的路由键。把已登记在 CC Switch `dsh` 供应商表里的键写回
//! `provider_id`，用量面板才能把直连和 DSH 中转的请求归到对应供应商；没有原始路由键、
//! 或键尚未登记时退回会话占位符。账号 OAuth 路由仍单独归到账号占位符。
//!
//! 数据流：
//! ```text
//! ~/.dsh/sessions/*/*/session.v4.jsonl.zstd → 逐帧解压 → 解析 assistant/message、compaction/summary
//!   → 去重 → 费用计算 → proxy_request_logs 表
//! ```

use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::proxy::usage::parser::TokenUsage;
use crate::services::{
    session_usage::{
        cost_columns, estimated_first_token_ms, estimated_latency_ms, metadata_modified_nanos,
        SessionSyncResult, SyncCursor,
    },
    sql_helpers::INPUT_TOKEN_SEMANTICS_FRESH,
    usage_stats::find_model_pricing,
};
use rust_decimal::Decimal;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    ffi::OsStr,
    fs,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

/// 写入 `proxy_request_logs.app_type` 的应用标识。
///
/// DSH 的模型请求无论直连还是走 `/dsh/` 本机中转，都会把用量写进会话日志；
/// 这里导入的部分统一记在 `dsh` 名下。Web 和 Desktop 共用 `$DSH_HOME/sessions`，
/// 会话里也没记是哪一端建的，所以两端的用量合并统计。
pub(crate) const DSH_APP_TYPE: &str = "dsh";

/// `session_usage_dedup` / `proxy_request_logs.data_source` 里的来源标识。
const DSH_DATA_SOURCE: &str = "dsh_session";
/// 无法归属时的占位供应商 ID：日志没有路由键，或路由键尚未登记为 `dsh` 供应商。
const DSH_PROVIDER_ID: &str = "_dsh_session";
/// 原始日志没有写路由键时，`provider_type` 仍标明这条记录来自会话日志导入。
const DSH_PROVIDER_TYPE: &str = "dsh_session";
/// DeepSeek 账号（OAuth 登录）路由的请求单独记一个占位供应商，用量面板能分开看
/// 登录账号和 API Key 供应商各用了多少。Web 和 Desktop 共用同一份登录。
const DSH_ACCOUNT_PROVIDER_ID: &str = "_dsh_account_session";
const DSH_ACCOUNT_PROVIDER_TYPE: &str = "dsh_account_session";
/// DSH 账号路由在会话日志 `source.provider` 里的名字（`@deepseek-ai/dsh-llm-deepseek-account`）。
const DSH_ACCOUNT_ROUTE: &str = "deepseek-account";

/// 游标里的解析器状态版本。版本 1 只保存 `step/start` 时间戳数组，没有保存
/// 供应商归属；看到旧版本（或空状态）时从文件头重放一次，给已经有占位符的历史行补归属。
/// 重放不会重复计费：每笔请求仍先经过 `session_usage_dedup`。
const DSH_PARSER_STATE_VERSION: u64 = 2;

/// zstd 帧魔数（little-endian 字节序）。
const ZSTD_MAGIC: u32 = 0xFD2F_B528;

/// 一张从会话日志里解析出来、还没入库的请求。
struct PendingRequest {
    request_id: String,
    model: String,
    usage: TokenUsage,
    created_at_ms: i64,
    latency_ms: i64,
    first_token_ms: Option<i64>,
    session_id: String,
    /// DSH 日志里的原始路由键：账号 `deepseek-account`，或 `llm-pi-ai` 的供应商 id。
    provider: Option<String>,
}

/// 扫描并导入 DSH 会话用量（后台定时任务与手动同步共用）。
pub(crate) fn sync_dsh_usage(
    db: &Database,
    cursors: &crate::services::session_usage::SyncCursors,
) -> Result<SessionSyncResult, AppError> {
    sync_dsh_usage_from_with_cursors(db, &dsh_sessions_root(), cursors)
}

/// DSH 的会话根目录：`$DSH_HOME/sessions`，未设置环境变量时用 `~/.dsh/sessions`。
///
/// 与 DSH 自身、会话浏览器（`dsh_config::data_dir`）同一套规则，用户把 home
/// 指到别处时统计跟着走。
pub(crate) fn dsh_sessions_root() -> PathBuf {
    crate::dsh_config::data_dir().join("sessions")
}

/// [`sync_dsh_usage`] 的可注入根目录版本，测试用临时目录。
#[cfg(test)]
pub(crate) fn sync_dsh_usage_from(
    db: &Database,
    root: &Path,
) -> Result<SessionSyncResult, AppError> {
    sync_dsh_usage_from_with_cursors(
        db,
        root,
        &crate::services::session_usage::load_sync_cursors(db)?,
    )
}

fn sync_dsh_usage_from_with_cursors(
    db: &Database,
    root: &Path,
    cursors: &crate::services::session_usage::SyncCursors,
) -> Result<SessionSyncResult, AppError> {
    let mut result = SessionSyncResult::default();
    // 之前尚未登记的原始路由键，现在已经有对应供应商卡时直接认领已有用量。
    // 每轮扫描前都做一次幂等 UPDATE，用户删掉全部会话目录或暂时没有新增用量也不影响。
    {
        let conn = lock_conn!(db.conn);
        backfill_registered_provider_ids(&conn)?;
    }
    // 目录层级：sessions/<项目>/<会话>/session.v4.jsonl(.zstd)
    let Ok(projects) = fs::read_dir(root) else {
        return Ok(result);
    };
    for project in projects.flatten() {
        let Ok(sessions) = fs::read_dir(project.path()) else {
            continue;
        };
        for session in sessions.flatten() {
            let session_dir = session.path();
            if !session_dir.is_dir() {
                continue;
            }
            // 会话目录名就是编码后的 session id（`session-<uuid>`），先写到
            // 目录名上，读文件时不用等表头也是稳定的。
            let session_id = session.file_name().to_string_lossy().into_owned();
            let Ok(entries) = fs::read_dir(&session_dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if !is_session_log(&path) {
                    continue;
                }
                let key = format!("dsh:{}", path.to_string_lossy());
                match sync_file(db, &path, &session_id, &key, cursors) {
                    Ok(part) => result.merge(part),
                    Err(error) => result
                        .errors
                        .push(format!("DeepSeek Harness 会话 {}: {error}", path.display())),
                }
            }
        }
    }
    Ok(result)
}

/// 把日志里已经保存的原始 DSH 路由键，解析为 `providers.id`。
///
/// 只有同时满足 `(id, app_type = 'dsh')` 的卡才算已登记，因为用量查询就是按这两个字段
/// JOIN 供应商表取显示名；旧表里同 id 但 `app_type` 不同的残留行不能作为归属依据。
fn resolve_provider_id(
    conn: &rusqlite::Connection,
    provider: Option<&str>,
    cache: &mut HashMap<String, String>,
) -> Result<String, AppError> {
    let Some(provider) = provider.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(DSH_PROVIDER_ID.to_string());
    };
    if let Some(resolved) = cache.get(provider) {
        return Ok(resolved.clone());
    }
    let registered: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM providers WHERE id = ?1 AND app_type = ?2)",
        rusqlite::params![provider, DSH_APP_TYPE],
        |row| row.get(0),
    )?;
    let resolved = if registered {
        provider.to_string()
    } else {
        DSH_PROVIDER_ID.to_string()
    };
    cache.insert(provider.to_string(), resolved.clone());
    Ok(resolved)
}

/// 会话行的最终 `(provider_id, provider_type)`。
///
/// `provider_type` 保存日志里的原始路由键（即使尚未登记），以便用户以后新建同 id 的卡时，
/// 既有用量无需再扫一遍日志就能回填。OAuth 和完全没有路由键的记录保持原来的占位分类。
fn dsh_provider_attribution(
    conn: &rusqlite::Connection,
    request: &PendingRequest,
    cache: &mut HashMap<String, String>,
) -> Result<(String, String), AppError> {
    let Some(provider) = request
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return Ok((DSH_PROVIDER_ID.to_string(), DSH_PROVIDER_TYPE.to_string()));
    };
    if provider == DSH_ACCOUNT_ROUTE {
        return Ok((
            DSH_ACCOUNT_PROVIDER_ID.to_string(),
            DSH_ACCOUNT_PROVIDER_TYPE.to_string(),
        ));
    }
    Ok((
        resolve_provider_id(conn, Some(provider), cache)?,
        provider.to_string(),
    ))
}

/// 幂等回填：日志原键已知、但以前因为未登记而只能落占位符的 Harness 会话行。
/// 只更新 Harness 会话导入且 `provider_id` 仍为占位符的行，不碰代理直写记录或其它应用。
fn backfill_registered_provider_ids(conn: &rusqlite::Connection) -> Result<usize, AppError> {
    let changed = conn.execute(
        "UPDATE proxy_request_logs
            SET provider_id = provider_type
          WHERE data_source = ?1
            AND app_type = ?2
            AND provider_id = ?3
            AND provider_type IS NOT NULL
            AND provider_type <> ?4
            AND provider_type <> ?5
            AND provider_type <> ?6
            AND EXISTS (
                SELECT 1 FROM providers p
                 WHERE p.id = proxy_request_logs.provider_type
                   AND p.app_type = ?2
            )",
        rusqlite::params![
            DSH_DATA_SOURCE,
            DSH_APP_TYPE,
            DSH_PROVIDER_ID,
            DSH_PROVIDER_TYPE,
            DSH_ACCOUNT_PROVIDER_TYPE,
            DSH_ACCOUNT_ROUTE
        ],
    )?;
    Ok(changed)
}

/// 只认 DSH 的会话日志文件：`session.<版本>.jsonl` 或 `session.<版本>.jsonl.zstd`。
fn is_session_log(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    let Some(name) = path.file_name().and_then(OsStr::to_str) else {
        return false;
    };
    name.starts_with("session.") && (name.ends_with(".jsonl") || name.ends_with(".jsonl.zstd"))
}

/// 一次同步从会话日志里读到的增量。
struct SessionChunk {
    /// 只含完整帧（`.zstd`）或完整行（纯 JSONL）的 JSONL 文本。
    text: Vec<u8>,
    /// 每个完整帧/行在 `text` 里的结束位置，以及它在文件里的绝对结束位置。
    boundaries: Vec<(usize, i64)>,
    /// 续读起点是否落在合法边界上；不是说明文件被重写过，需要从头重扫。
    boundary_ok: bool,
}

/// 解码 DSH 游标里的解析器状态，返回 `(generation, step/start 时间表)`。
///
/// generation 1 是上游旧版直接序列化的 `Vec<((turn, step), time)>`；从 generation 2 起
/// 改为带版本的对象，既保留增量续读所需的未完成步骤，也能让一次格式升级只触发一次重放。
fn decode_dsh_parser_state(raw: &str) -> Result<(u64, HashMap<(u64, u64), i64>), AppError> {
    let value: Value = serde_json::from_str(raw)
        .map_err(|error| AppError::Config(format!("Invalid DSH session parser state: {error}")))?;
    let (version, steps) = if value.is_array() {
        (1, value)
    } else {
        let version = value
            .get("version")
            .and_then(Value::as_u64)
            .ok_or_else(|| {
                AppError::Config("Invalid DSH session parser state: missing version".into())
            })?;
        (
            version,
            value
                .get("steps")
                .cloned()
                .unwrap_or_else(|| Value::Array(Vec::new())),
        )
    };
    let steps = serde_json::from_value::<Vec<((u64, u64), i64)>>(steps)
        .map_err(|error| AppError::Config(format!("Invalid DSH session parser state: {error}")))?
        .into_iter()
        .collect();
    Ok((version, steps))
}

fn sync_file(
    db: &Database,
    path: &Path,
    session_id: &str,
    key: &str,
    cursors: &HashMap<String, SyncCursor>,
) -> Result<SessionSyncResult, AppError> {
    let metadata = fs::metadata(path).map_err(|error| AppError::io(path, error))?;
    let modified = metadata_modified_nanos(&metadata);
    let size = metadata.len() as i64;
    let cursor = cursors.get(key);
    let decoded_state = cursor
        .and_then(|cursor| cursor.parser_state.as_deref())
        .map(decode_dsh_parser_state)
        .transpose()?;
    let current_generation = decoded_state
        .as_ref()
        .is_some_and(|(version, _)| *version >= DSH_PARSER_STATE_VERSION);
    // 上次已经处理到文件末尾、文件也没变：直接跳过。
    if cursor.is_some_and(|cursor| {
        cursor.last_modified == modified && cursor.last_byte_offset == Some(size)
    }) && current_generation
    {
        return Ok(SessionSyncResult::default());
    }

    // 从上次处理到的字节位置续读。会话日志只会追加，整份重读/重解压是 O(文件长度) 的
    // 无谓开销：一个长会话每次同步都要把所有历史重新解一遍。
    // 旧版解析器状态没有保存供应商归属：不沿用旧偏移，从文件头重放一次；
    // 去重账本会挡住重复计费，同时给仍为占位符的历史行补上归属。
    let mut start = cursor
        .filter(|_| current_generation)
        .and_then(|cursor| cursor.last_byte_offset)
        .filter(|offset| (0..=size).contains(offset))
        .unwrap_or(0);
    let mut chunk = read_chunk(path, start)?;
    if !chunk.boundary_ok {
        // 续读点不在帧头说明文件被重写过，从头重扫（去重账本保证不会重复入库）。
        start = 0;
        chunk = read_chunk(path, 0)?;
    }
    // 还没有完整帧（刚创建、正在写第一帧）或没有新内容：这一轮先不动游标，下一轮再看，
    // 别把它当成同步错误。
    if chunk.text.is_empty() {
        return Ok(SessionSyncResult {
            files_scanned: 1,
            ..Default::default()
        });
    }
    let mut step_starts: HashMap<(u64, u64), i64> = if start > 0 {
        decoded_state.map(|(_, steps)| steps).unwrap_or_default()
    } else {
        HashMap::new()
    };
    let pending = collect_requests(&chunk.text, session_id, &mut step_starts);
    let parser_state = serde_json::to_string(&serde_json::json!({
        "version": DSH_PARSER_STATE_VERSION,
        "steps": step_starts.iter().collect::<Vec<_>>(),
    }))
    .map_err(|error| AppError::Config(error.to_string()))?;
    // 游标推进到这批增量最后一个完整帧的末尾：下一轮只读新追加的部分。测试与真实日志里
    // 一次 append 就是一帧，所以窗口边界永远落在帧边界上。
    let next_offset = chunk
        .boundaries
        .last()
        .map(|(_, file_end)| *file_end)
        .unwrap_or(start);

    let mut result = SessionSyncResult {
        files_scanned: 1,
        ..Default::default()
    };
    let mut conn = lock_conn!(db.conn);
    let tx = conn.transaction()?;
    let mut provider_cache: HashMap<String, String> = HashMap::new();
    for request in pending {
        let (provider_id, provider_type) =
            dsh_provider_attribution(&tx, &request, &mut provider_cache)?;
        // 先记长期收据：日志被重写、分叉或明细行被汇总剪掉之后，都不会重导。
        if tx.execute(
            "INSERT OR IGNORE INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
             VALUES (?1, ?2, ?2, 1)",
            rusqlite::params![DSH_DATA_SOURCE, request.request_id],
        )? == 0
        {
            result.skipped += 1;
            // 重放旧日志时只修归属，不重算费用、不改 token 数，也不新增用量记录。
            // 只认领 Harness 自己写的占位行；已有归属的行和代理直写的行都不动。
            tx.execute(
                "UPDATE proxy_request_logs
                    SET provider_id = ?1, provider_type = ?2
                  WHERE data_source = ?3 AND app_type = ?4
                    AND request_id = ?5 AND provider_id = ?6",
                rusqlite::params![
                    provider_id,
                    provider_type,
                    DSH_DATA_SOURCE,
                    DSH_APP_TYPE,
                    request.request_id,
                    DSH_PROVIDER_ID
                ],
            )?;
            continue;
        }
        // DSH 的模型 id 可能带 `<路由>:<模型>` 前缀（如 `global:deepseek-v4.1-flash`）。
        // 计价按去掉前缀的模型名，并把真正用于计价的 id 记在 pricing_model 上，
        // 面板的模型分组也按它收敛，避免同一个模型被拆成两行。
        let pricing_model = resolve_pricing_model(&tx, &request.model);
        let priced_as = pricing_model.as_deref().unwrap_or(&request.model);
        let amounts = cost_columns(
            DSH_APP_TYPE,
            &request.usage,
            find_model_pricing(&tx, priced_as).as_ref(),
            Decimal::ONE,
        );
        tx.execute(
            "INSERT OR IGNORE INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model, pricing_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                latency_ms, first_token_ms, status_code, session_id, provider_type, is_streaming,
                cost_multiplier, created_at, data_source, input_token_semantics
            ) VALUES (?1, ?2, ?3, ?4, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, 200, ?17, ?18, 1, '1', ?19, ?20, ?21)",
            rusqlite::params![
                request.request_id,
                provider_id,
                DSH_APP_TYPE,
                request.model,
                pricing_model,
                request.usage.input_tokens,
                request.usage.output_tokens,
                request.usage.cache_read_tokens,
                request.usage.cache_creation_tokens,
                amounts[0],
                amounts[1],
                amounts[2],
                amounts[3],
                amounts[4],
                request.latency_ms,
                request.first_token_ms,
                request.session_id,
                provider_type,
                request.created_at_ms / 1000,
                DSH_DATA_SOURCE,
                INPUT_TOKEN_SEMANTICS_FRESH,
            ],
        )?;
        result.imported += 1;
    }
    update_dsh_sync_state(&tx, key, modified, size, next_offset, &parser_state)?;
    tx.commit()?;
    Ok(result)
}

/// 游标同时记下文件大小（判断“这一轮没新内容”）和已处理到的字节位置（下一轮从这里续读）。
fn update_dsh_sync_state(
    conn: &rusqlite::Connection,
    file_path: &str,
    last_modified: i64,
    file_size: i64,
    byte_offset: i64,
    parser_state: &str,
) -> Result<(), AppError> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    conn.prepare_cached(
        "INSERT OR REPLACE INTO session_log_sync
             (file_path, last_modified, last_line_offset, last_synced_at, last_byte_offset, parser_state)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )
    .and_then(|mut stmt| {
        stmt.execute(rusqlite::params![
            file_path,
            last_modified,
            file_size,
            now,
            byte_offset,
            parser_state
        ])
    })
    .map_err(|error| AppError::Database(format!("更新同步状态失败: {error}")))?;
    Ok(())
}

/// 从 `start` 读到文件末尾，只留下完整的帧或完整的行。
fn read_chunk(path: &Path, start: i64) -> Result<SessionChunk, AppError> {
    let mut file = fs::File::open(path).map_err(|error| AppError::io(path, error))?;
    if start > 0 {
        file.seek(SeekFrom::Start(start as u64))
            .map_err(|error| AppError::io(path, error))?;
    }
    let mut tail = Vec::new();
    file.read_to_end(&mut tail)
        .map_err(|error| AppError::io(path, error))?;
    if path.extension().and_then(OsStr::to_str) == Some("zstd") {
        decode_zstd_frames(&tail, start, path)
    } else {
        Ok(complete_lines(&tail, start))
    }
}

/// 逐帧解压拼接的 zstd 流：只在解出完整帧时前移，末尾写了一半的帧留给下一轮。
fn decode_zstd_frames(tail: &[u8], start: i64, path: &Path) -> Result<SessionChunk, AppError> {
    let boundary_ok =
        tail.len() < 4 || u32::from_le_bytes([tail[0], tail[1], tail[2], tail[3]]) == ZSTD_MAGIC;
    let (frames, _torn) = scan_zstd_frames(tail);
    let mut text = Vec::new();
    let mut boundaries = Vec::with_capacity(frames.len());
    for (frame_start, frame_end) in frames {
        let decoded = zstd::stream::decode_all(&tail[frame_start..frame_end]).map_err(|error| {
            AppError::Message(format!(
                "解压 DSH 会话日志帧失败（{} 第 {} 字节处）: {error}",
                path.display(),
                start + frame_start as i64
            ))
        })?;
        text.extend_from_slice(&decoded);
        boundaries.push((text.len(), start + frame_end as i64));
    }
    Ok(SessionChunk {
        text,
        boundaries,
        boundary_ok,
    })
}

/// 纯 JSONL：只取到最后一个换行符，没写完的那一行留给下一轮。
fn complete_lines(tail: &[u8], start: i64) -> SessionChunk {
    let end = tail
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map(|index| index + 1)
        .unwrap_or(0);
    let text = tail[..end].to_vec();
    SessionChunk {
        text,
        boundaries: vec![(end, start + end as i64)],
        boundary_ok: true,
    }
}

/// 按 zstd 帧结构扫描拼接流，返回完整帧的字节区间和可能存在的残缺尾帧起点。
///
/// 只做结构扫描、不解压：这样才能在不解码的情况下判断“最后一帧是否写完整”。
fn scan_zstd_frames(buffer: &[u8]) -> (Vec<(usize, usize)>, Option<usize>) {
    let mut frames = Vec::new();
    let mut offset = 0usize;
    while offset < buffer.len() {
        let start = offset;
        if buffer.len() - offset < 4 {
            return (frames, Some(start));
        }
        let magic = u32::from_le_bytes([
            buffer[offset],
            buffer[offset + 1],
            buffer[offset + 2],
            buffer[offset + 3],
        ]);
        if magic != ZSTD_MAGIC {
            return (frames, Some(start));
        }
        offset += 4;
        if offset == buffer.len() {
            return (frames, Some(start));
        }
        let descriptor = buffer[offset];
        offset += 1;
        if descriptor & 0x18 != 0 {
            // 保留位非零：不是合法的帧头，当作残缺尾帧停下。
            return (frames, Some(start));
        }
        let content_size_flag = descriptor >> 6;
        let single_segment = descriptor & 0x20 != 0;
        let checksum = descriptor & 0x04 != 0;
        let dictionary_flag = descriptor & 0x03;
        let dictionary_bytes = if dictionary_flag == 3 {
            4
        } else {
            usize::from(dictionary_flag)
        };
        let content_size_bytes = if content_size_flag == 0 {
            if single_segment {
                1
            } else {
                0
            }
        } else {
            1usize << content_size_flag
        };
        let window_descriptor_bytes = if single_segment { 0 } else { 1 };
        let remaining = window_descriptor_bytes + dictionary_bytes + content_size_bytes;
        if buffer.len() - offset < remaining {
            return (frames, Some(start));
        }
        offset += remaining;

        loop {
            if buffer.len() - offset < 3 {
                return (frames, Some(start));
            }
            let header = u32::from(buffer[offset])
                | (u32::from(buffer[offset + 1]) << 8)
                | (u32::from(buffer[offset + 2]) << 16);
            offset += 3;
            let last_block = header & 1 != 0;
            let block_type = (header >> 1) & 0x03;
            let block_size = (header >> 3) as usize;
            if block_type == 0x03 {
                // 保留块类型：结构损坏，不再往后扫。
                return (frames, Some(start));
            }
            let payload_bytes = if block_type == 0x01 { 1 } else { block_size };
            if buffer.len() - offset < payload_bytes {
                return (frames, Some(start));
            }
            offset += payload_bytes;
            if last_block {
                break;
            }
        }
        if checksum {
            if buffer.len() - offset < 4 {
                return (frames, Some(start));
            }
            offset += 4;
        }
        frames.push((start, offset));
    }
    (frames, None)
}

/// 逐行解析会话日志，收集所有带用量的 `assistant/message` 和 `compaction/summary`。
fn collect_requests(
    text: &[u8],
    session_id: &str,
    step_starts: &mut HashMap<(u64, u64), i64>,
) -> Vec<PendingRequest> {
    let mut requests = Vec::new();
    // (turn, step) → step/start 时间，用来估算本次请求的耗时与首字。
    for line in text.split(|byte| *byte == b'\n') {
        if line.iter().all(|byte| byte.is_ascii_whitespace()) {
            continue;
        }
        let Ok(value) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        match value.get("type").and_then(Value::as_str) {
            Some("step/start") => {
                let data = &value["data"];
                let key = (
                    data.get("turn").and_then(Value::as_u64).unwrap_or(u64::MAX),
                    data.get("step").and_then(Value::as_u64).unwrap_or(u64::MAX),
                );
                if let Some(time) = value.get("time").and_then(Value::as_i64) {
                    step_starts.insert(key, time);
                }
            }
            Some("assistant/message") => {
                if let Some(request) = parse_assistant_message(&value, session_id, step_starts) {
                    requests.push(request);
                    step_starts.remove(&(
                        value["data"]["turn"].as_u64().unwrap_or(u64::MAX),
                        value["data"]["step"].as_u64().unwrap_or(u64::MAX),
                    ));
                }
            }
            Some("compaction/summary") => {
                requests.extend(parse_compaction_summary(&value, session_id));
            }
            _ => {}
        }
    }
    requests
}

fn parse_assistant_message(
    value: &Value,
    session_id: &str,
    step_starts: &HashMap<(u64, u64), i64>,
) -> Option<PendingRequest> {
    let data = value.get("data")?;
    let usage = parse_usage(data)?;
    let created_at_ms = value.get("time").and_then(Value::as_i64)?;
    let message = data.get("message");
    let message_id = message
        .and_then(|message| message.get("id"))
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        // 没有 message id 时退化为整行内容的指纹，同样能保证不重复入库。
        .unwrap_or_else(|| format!("{:x}", Sha256::digest(value.to_string().as_bytes())));
    let model = message
        .and_then(|message| message.pointer("/source/model"))
        .and_then(Value::as_str)
        .filter(|model| !model.is_empty())
        .unwrap_or("unknown");
    let provider = message
        .and_then(|message| message.pointer("/source/provider"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|provider| !provider.is_empty())
        .map(str::to_owned);

    let step_start = step_starts.get(&(
        data.get("turn").and_then(Value::as_u64).unwrap_or(u64::MAX),
        data.get("step").and_then(Value::as_u64).unwrap_or(u64::MAX),
    ));
    let latency_ms = step_start
        .and_then(|start| estimated_latency_ms(*start, created_at_ms))
        .unwrap_or(0);
    let first_token_ms = match (step_start, first_output_time(data.get("stream"))) {
        (Some(start), Some(first_output)) if latency_ms > 0 => {
            estimated_first_token_ms(*start, first_output, latency_ms)
        }
        _ => None,
    };

    Some(PendingRequest {
        // 按 message id 去重，不按会话：分叉出来的会话会把父会话的前缀原样抄进新日志
        // （header.seedLength），同一次模型调用会在两个文件里各出现一次，只应记一次。
        request_id: format!("dsh:{message_id}"),
        model: model.to_owned(),
        usage: TokenUsage {
            model: Some(model.to_owned()),
            message_id: Some(message_id),
            ..usage
        },
        created_at_ms,
        latency_ms,
        first_token_ms,
        session_id: session_id.to_owned(),
        provider,
    })
}

/// 一次压缩（`/compact` 或自动压缩）的摘要请求。
///
/// `compactionId` 是 DSH 给每次压缩生成的 UUID，分叉会话会原样抄过去，所以和
/// message id 一样跨文件去重。没有它的只有最早的 v0 日志，DSH 迁移时会补一个新 id，
/// 按内容指纹去重会把迁移前后的两份各记一次，直接跳过。
fn parse_compaction_summary(value: &Value, session_id: &str) -> Option<PendingRequest> {
    let data = value.get("data")?;
    let usage = parse_usage(data)?;
    let text = |key: &str| {
        data.get(key)
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
    };
    let compaction_id = text("compactionId")?;
    let model = text("model").unwrap_or("unknown");
    Some(PendingRequest {
        request_id: format!("dsh:compaction:{compaction_id}"),
        model: model.to_owned(),
        usage: TokenUsage {
            model: Some(model.to_owned()),
            ..usage
        },
        created_at_ms: value.get("time").and_then(Value::as_i64)?,
        latency_ms: 0,
        first_token_ms: None,
        session_id: session_id.to_owned(),
        provider: text("provider")
            .map(str::trim)
            .filter(|provider| !provider.is_empty())
            .map(str::to_owned),
    })
}

/// 读事件 `data.usage` 里的四项 token；没有用量或全为 0 时返回 `None`。
fn parse_usage(data: &Value) -> Option<TokenUsage> {
    let usage = data.get("usage")?;
    let usage = TokenUsage {
        input_tokens: token_count(usage.get("inputTokens")),
        output_tokens: token_count(usage.get("outputTokens")),
        cache_read_tokens: token_count(usage.get("cacheReadTokens")),
        cache_creation_tokens: token_count(usage.get("cacheWriteTokens")),
        ..Default::default()
    };
    (usage.input_tokens != 0
        || usage.output_tokens != 0
        || usage.cache_read_tokens != 0
        || usage.cache_creation_tokens != 0)
        .then_some(usage)
}

/// `stream` 里最早一块的时间戳：`time` 是整块的发送时间，`time0` 是打包块的起始时间。
fn first_output_time(stream: Option<&Value>) -> Option<i64> {
    stream?
        .as_array()?
        .iter()
        .flat_map(|entry| [entry.get("time"), entry.get("time0")])
        .flatten()
        .filter_map(Value::as_i64)
        .min()
}

fn token_count(value: Option<&Value>) -> u32 {
    value
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(u64::from(u32::MAX)) as u32
}

/// DSH 的模型 id 可能带 `<路由>:<模型>` 前缀（例如网关写入的
/// `global:deepseek-v4.1-flash`）。原样查得到定价时不动；查不到就把去掉前缀的
/// 裸模型名交给 `pricing_model` 列。
///
/// 关键在于**当时有没有价都要记下裸名**：`pricing_model` 为空时，
/// `backfill_missing_usage_costs` 会回落到 `model` 列，而
/// `clean_model_id_for_pricing` 取的是 `:` **前**的部分，`global:<新模型>` 会被
/// 当成 `global` 去查，之后定价表补上 `<新模型>` 也永远补不回费用；记下裸名后，
/// 补价时按 `pricing_model` 就能命中。
///
/// 不直接改写 `model` 列：请求日志仍显示 DSH 真实写入的 id，和其余会话导入器
/// 一致；只有计价与模型分组收敛到干净的名字。
fn resolve_pricing_model(conn: &rusqlite::Connection, model: &str) -> Option<String> {
    if find_model_pricing(conn, model).is_some() {
        return None;
    }
    let (_, stripped) = model.split_once(':')?;
    (!stripped.is_empty()).then(|| stripped.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use serial_test::serial;

    /// 一帧 = 一个事件批次。真实写入器每批追加一帧，测试里也用同样形状。
    fn frame(events: &[Value]) -> Vec<u8> {
        let text = events
            .iter()
            .map(|event| format!("{event}\n"))
            .collect::<String>();
        zstd::stream::encode_all(text.as_bytes(), 3).unwrap()
    }

    fn header() -> Value {
        json!({"type":"session","version":4,"id":"session-test","createdAt":1_792_746_632_526i64,
               "cwd":"D:\\proj","isSeeded":false,"delegationDepth":0,"agentPreset":"standard"})
    }

    fn step_start(turn: u64, step: u64, time: i64) -> Value {
        json!({"type":"step/start","seq":1,"time":time,"data":{"turn":turn,"step":step}})
    }

    #[allow(clippy::too_many_arguments)]
    fn assistant_message(
        turn: u64,
        step: u64,
        id: &str,
        time: i64,
        model: &str,
        input: u64,
        output: u64,
        cache_read: u64,
        first_output: i64,
    ) -> Value {
        json!({
            "type":"assistant/message","seq":2,"time":time,
            "data":{
                "turn":turn,"step":step,
                "message":{"role":"assistant","id":id,
                    "source":{"kind":"model","provider":"deepseek-account","model":model},
                    "content":[{"type":"text","text":"ok"}]},
                "usage":{"inputTokens":input,"outputTokens":output,
                         "cacheReadTokens":cache_read,"cacheWriteTokens":0},
                "stream":[{"type":"chunk","time":first_output,"chunk":{"type":"block-start","index":0}}]
            }
        })
    }

    fn compaction_summary(id: &str, time: i64, provider: &str, usage: Option<Value>) -> Value {
        let mut event = json!({
            "type":"compaction/summary","seq":5,"time":time,
            "data":{
                "compactionId":id,
                "summary":[{"type":"text","text":"summary"}],
                "rawOutput":[{"type":"text","text":"summary"}],
                "llmStreamCall":true,
                "shadowedRange":{"start":1,"end":4},"shadowedSeqs":[1,2,3,4],
                "shadowedTokenCount":5_000,
                "provider":provider,"model":"deepseek-flash","maxTokens":8_192
            }
        });
        if let Some(usage) = usage {
            event["data"]["usage"] = usage;
        }
        event
    }

    fn write_lines(path: &Path, events: &[Value]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            path,
            events
                .iter()
                .map(|event| format!("{event}\n"))
                .collect::<String>(),
        )
        .unwrap();
    }

    fn row_count(db: &Database) -> i64 {
        db.conn
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |row| {
                row.get(0)
            })
            .unwrap()
    }

    #[test]
    fn dsh_usage_counts_each_compaction_request_once() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("--proj--");
        let path = project.join("session-test").join("session.v4.jsonl.zstd");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let time = 1_700_000_003_000;
        let conversation = [
            header(),
            step_start(1, 1, time - 3_000),
            assistant_message(1, 1, "m1", time, "deepseek-flash", 100, 50, 900, time),
        ];
        // 推理 token 已含在输出里，不另外相加。
        let usage = json!({"inputTokens":30,"outputTokens":400,"cacheReadTokens":4_000,
            "cacheWriteTokens":7,"reasoningTokens":120,"totalTokens":4_437});
        let compactions = [
            json!({"type":"compaction/start","seq":4,"time":time + 1_000,
                   "data":{"compactionId":"c1","turn":null}}),
            compaction_summary("c1", time + 9_000, DSH_ACCOUNT_ROUTE, Some(usage.clone())),
            json!({"type":"compaction/end","seq":7,"time":time + 9_000,
                   "data":{"compactionId":"c1","turn":null}}),
            compaction_summary("c2", time + 20_000, "my-relay", Some(usage.clone())),
            // 供应商没报用量、用量全 0、v0 日志没有 compactionId：都不入库。
            compaction_summary("c3", time + 30_000, "my-relay", None),
            compaction_summary(
                "c4",
                time + 40_000,
                "my-relay",
                Some(json!({"inputTokens":0,"outputTokens":0})),
            ),
            compaction_summary("", time + 50_000, "my-relay", Some(usage)),
        ];

        fs::write(&path, frame(&conversation)).unwrap();
        assert_eq!(sync_dsh_usage_from(&db, dir.path()).unwrap().imported, 1);
        // 压缩事件在已有游标之后追加，按增量读到。
        let mut bytes = frame(&conversation);
        bytes.extend(frame(&compactions));
        fs::write(&path, &bytes).unwrap();
        assert_eq!(sync_dsh_usage_from(&db, dir.path()).unwrap().imported, 2);

        {
            let conn = db.conn.lock().unwrap();
            let rows = conn
                .prepare(
                    "SELECT request_id, provider_id, model, input_tokens, output_tokens,
                            cache_read_tokens, cache_creation_tokens, created_at, session_id
                     FROM proxy_request_logs WHERE request_id LIKE 'dsh:compaction:%'
                     ORDER BY created_at",
                )
                .unwrap()
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        [row.get(3)?, row.get(4)?, row.get(5)?, row.get(6)?],
                        row.get::<_, i64>(7)?,
                        row.get::<_, String>(8)?,
                    ))
                })
                .unwrap()
                .collect::<Result<Vec<(String, String, String, [i64; 4], i64, String)>, _>>()
                .unwrap();
            let expected = |id: &str, provider: &str, at_ms: i64| {
                (
                    format!("dsh:compaction:{id}"),
                    provider.to_string(),
                    "deepseek-flash".to_string(),
                    [30, 400, 4_000, 7],
                    at_ms / 1000,
                    "session-test".to_string(),
                )
            };
            assert_eq!(
                rows,
                vec![
                    expected("c1", DSH_ACCOUNT_PROVIDER_ID, time + 9_000),
                    expected("c2", DSH_PROVIDER_ID, time + 20_000),
                ]
            );
        }

        // 游标丢失后整份重读、分叉会话抄走同一段日志，都不重复计数。
        db.conn
            .lock()
            .unwrap()
            .execute("DELETE FROM session_log_sync", [])
            .unwrap();
        let fork = project.join("session-fork").join("session.v4.jsonl.zstd");
        fs::create_dir_all(fork.parent().unwrap()).unwrap();
        fs::write(&fork, &bytes).unwrap();
        let again = sync_dsh_usage_from(&db, dir.path()).unwrap();
        assert_eq!((again.imported, again.skipped), (0, 6));
        assert_eq!(row_count(&db), 3);
    }

    #[test]
    fn dsh_usage_imports_messages_with_tokens_timing_and_dedup() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join("--proj--")
            .join("session-test")
            .join("session.v4.jsonl");
        let events = vec![
            header(),
            step_start(1, 1, 1_700_000_000_000),
            assistant_message(
                1,
                1,
                "m1",
                1_700_000_003_000,
                "deepseek-flash",
                100,
                50,
                900,
                1_700_000_000_200,
            ),
            step_start(1, 2, 1_700_000_010_000),
            // 第二次调用走 API Key 供应商（pi-ai 路由），不是 DeepSeek 账号
            {
                let mut message = assistant_message(
                    1,
                    2,
                    "m2",
                    1_700_000_012_500,
                    "deepseek-pro",
                    20,
                    10,
                    1_000,
                    1_700_000_010_300,
                );
                message["data"]["message"]["source"]["provider"] = json!("gateway");
                message
            },
        ];
        write_lines(&path, &events);

        let first = sync_dsh_usage_from(&db, dir.path()).unwrap();
        assert_eq!(first.files_scanned, 1);
        assert_eq!(first.imported, 2);
        assert!(first.errors.is_empty(), "{:?}", first.errors);
        assert_eq!(row_count(&db), 2);

        {
            let conn = db.conn.lock().unwrap();
            let mut stmt = conn
                .prepare(
                    "SELECT app_type, provider_id, model, input_tokens, output_tokens,
                            cache_read_tokens, latency_ms, first_token_ms, session_id,
                            input_token_semantics, data_source, created_at
                     FROM proxy_request_logs ORDER BY created_at, first_token_ms",
                )
                .unwrap();
            let rows = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, i64>(4)?,
                        row.get::<_, i64>(5)?,
                        row.get::<_, i64>(6)?,
                        row.get::<_, Option<i64>>(7)?,
                        row.get::<_, Option<String>>(8)?,
                        row.get::<_, i64>(9)?,
                        row.get::<_, String>(10)?,
                        row.get::<_, i64>(11)?,
                    ))
                })
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            assert_eq!(
                rows,
                vec![
                    (
                        "dsh".to_string(),
                        "_dsh_account_session".to_string(),
                        "deepseek-flash".to_string(),
                        100,
                        50,
                        900,
                        3_000,
                        Some(200),
                        Some("session-test".to_string()),
                        INPUT_TOKEN_SEMANTICS_FRESH,
                        "dsh_session".to_string(),
                        1_700_000_003,
                    ),
                    (
                        "dsh".to_string(),
                        "_dsh_session".to_string(),
                        "deepseek-pro".to_string(),
                        20,
                        10,
                        1_000,
                        2_500,
                        Some(300),
                        Some("session-test".to_string()),
                        INPUT_TOKEN_SEMANTICS_FRESH,
                        "dsh_session".to_string(),
                        1_700_000_012,
                    ),
                ]
            );
        }

        // 没变化就不重扫。
        let unchanged = sync_dsh_usage_from(&db, dir.path()).unwrap();
        assert_eq!(unchanged.files_scanned, 0);
        assert_eq!(unchanged.imported, 0);
    }

    #[test]
    fn dsh_usage_skips_already_imported_messages_after_growth() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join("--proj--")
            .join("session-test")
            .join("session.v4.jsonl");
        let mut events = vec![
            header(),
            step_start(1, 1, 1_700_000_000_000),
            assistant_message(
                1,
                1,
                "m1",
                1_700_000_003_000,
                "deepseek-flash",
                100,
                50,
                900,
                1_700_000_000_200,
            ),
        ];
        write_lines(&path, &events);
        assert_eq!(sync_dsh_usage_from(&db, dir.path()).unwrap().imported, 1);

        events.push(assistant_message(
            1,
            2,
            "m2",
            1_700_000_012_500,
            "deepseek-flash",
            20,
            10,
            1_000,
            1_700_000_010_300,
        ));
        write_lines(&path, &events);
        let second = sync_dsh_usage_from(&db, dir.path()).unwrap();
        assert_eq!(second.imported, 1);
        // 续读只读追加的那一段，之前那条根本不会被再读一遍，因此不会算作 skipped
        assert_eq!(second.skipped, 0);
        assert_eq!(row_count(&db), 2);
    }

    #[test]
    fn dsh_usage_decodes_concatenated_frames_and_waits_for_torn_tail() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join("--proj--")
            .join("session-test")
            .join("session.v4.jsonl.zstd");
        fs::create_dir_all(path.parent().unwrap()).unwrap();

        let first = frame(&[
            header(),
            step_start(1, 1, 1_700_000_000_000),
            assistant_message(
                1,
                1,
                "m1",
                1_700_000_003_000,
                "deepseek-flash",
                100,
                50,
                900,
                1_700_000_000_200,
            ),
        ]);
        let second = frame(&[assistant_message(
            1,
            2,
            "m2",
            1_700_000_012_500,
            "deepseek-flash",
            20,
            10,
            1_000,
            1_700_000_010_300,
        )]);
        let third = frame(&[assistant_message(
            1,
            3,
            "m3",
            1_700_000_020_000,
            "deepseek-flash",
            30,
            15,
            1_100,
            1_700_000_019_200,
        )]);

        // 两帧完整 + 第三帧只写了一半：正在运行的会话就是这个状态。
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&first);
        bytes.extend_from_slice(&second);
        bytes.extend_from_slice(&third[..third.len() / 2]);
        fs::write(&path, &bytes).unwrap();

        let partial = sync_dsh_usage_from(&db, dir.path()).unwrap();
        assert_eq!(partial.imported, 2);

        bytes.extend_from_slice(&third[third.len() / 2..]);
        fs::write(&path, &bytes).unwrap();
        let complete = sync_dsh_usage_from(&db, dir.path()).unwrap();
        assert_eq!(complete.imported, 1);
        // 前两帧上一轮已经处理过，这一轮从游标续读，不会再解一遍
        assert_eq!(complete.skipped, 0);
        assert_eq!(row_count(&db), 3);
    }

    #[test]
    fn dsh_usage_prices_known_models_and_keeps_unknown_models_at_zero() {
        let db = Database::memory().unwrap();
        {
            let conn = db.conn.lock().unwrap();
            // 覆盖内置定价：这条断言要的是「按 pricing 表算」，不是某个版本的种子数据。
            conn.execute(
                "INSERT OR REPLACE INTO model_pricing (model_id, display_name, input_cost_per_million,
                    output_cost_per_million, cache_read_cost_per_million, cache_creation_cost_per_million)
                 VALUES ('deepseek-flash', 'DeepSeek V4.1 Flash', '0.3', '1.2', '0.006', '0')",
                [],
            )
            .unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join("--proj--")
            .join("session-test")
            .join("session.v4.jsonl");
        write_lines(
            &path,
            &[
                header(),
                step_start(1, 1, 1_700_000_000_000),
                assistant_message(
                    1,
                    1,
                    "m1",
                    1_700_000_003_000,
                    "deepseek-flash",
                    1_000_000,
                    1_000_000,
                    1_000_000,
                    1_700_000_000_200,
                ),
                assistant_message(
                    1,
                    2,
                    "m2",
                    1_700_000_012_500,
                    "unpriced-model",
                    1_000_000,
                    1_000_000,
                    0,
                    1_700_000_010_300,
                ),
            ],
        );
        assert_eq!(sync_dsh_usage_from(&db, dir.path()).unwrap().imported, 2);

        let conn = db.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT model, input_cost_usd, output_cost_usd, cache_read_cost_usd, total_cost_usd
                 FROM proxy_request_logs ORDER BY model",
            )
            .unwrap();
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                ))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            rows[0],
            (
                "deepseek-flash".to_string(),
                "0.3".to_string(),
                "1.2".to_string(),
                "0.006".to_string(),
                "1.506".to_string(),
            )
        );
        assert_eq!(rows[1].0, "unpriced-model");
        assert_eq!(rows[1].4, "0");
    }

    #[test]
    fn dsh_usage_prices_route_prefixed_models_by_the_bare_model_name() {
        let db = Database::memory().unwrap();
        {
            let conn = db.conn.lock().unwrap();
            conn.execute(
                "INSERT OR REPLACE INTO model_pricing (model_id, display_name, input_cost_per_million,
                    output_cost_per_million, cache_read_cost_per_million, cache_creation_cost_per_million)
                 VALUES ('deepseek-v4.1-flash', 'DeepSeek V4.1 Flash', '1', '2', '0.1', '0')",
                [],
            )
            .unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join("--proj--")
            .join("session-test")
            .join("session.v4.jsonl");
        write_lines(
            &path,
            &[
                header(),
                step_start(1, 1, 1_700_000_000_000),
                assistant_message(
                    1,
                    1,
                    "m1",
                    1_700_000_003_000,
                    "global:deepseek-v4.1-flash",
                    1_000_000,
                    1_000_000,
                    0,
                    1_700_000_000_200,
                ),
            ],
        );
        assert_eq!(sync_dsh_usage_from(&db, dir.path()).unwrap().imported, 1);

        let conn = db.conn.lock().unwrap();
        let row = conn
            .query_row(
                "SELECT model, pricing_model, total_cost_usd FROM proxy_request_logs",
                [],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(row.0, "global:deepseek-v4.1-flash");
        assert_eq!(row.1.as_deref(), Some("deepseek-v4.1-flash"));
        assert_eq!(row.2, "3");
    }

    #[test]
    fn dsh_usage_reprices_prefixed_models_after_pricing_is_added() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join("--proj--")
            .join("session-test")
            .join("session.v4.jsonl");
        write_lines(
            &path,
            &[
                header(),
                step_start(1, 1, 1_700_000_000_000),
                assistant_message(
                    1,
                    1,
                    "m1",
                    1_700_000_003_000,
                    "global:brand-new-model",
                    1_000_000,
                    500_000,
                    0,
                    1_700_000_000_200,
                ),
            ],
        );
        assert_eq!(sync_dsh_usage_from(&db, dir.path()).unwrap().imported, 1);

        // 导入时还没有这个模型的定价：成本为 0，但裸模型名必须已经落库，
        // 否则之后补价时回填会回落到 `model` 列、把 `global` 当成模型名去查。
        {
            let conn = db.conn.lock().unwrap();
            let (pricing_model, total): (Option<String>, String) = conn
                .query_row(
                    "SELECT pricing_model, total_cost_usd FROM proxy_request_logs",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert_eq!(pricing_model.as_deref(), Some("brand-new-model"));
            assert_eq!(total, "0");
        }

        // 之后补上定价：回填按 pricing_model 命中，把这条历史行重算。
        {
            let conn = db.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO model_pricing (model_id, display_name, input_cost_per_million,
                    output_cost_per_million, cache_read_cost_per_million, cache_creation_cost_per_million)
                 VALUES ('brand-new-model', 'Brand New Model', '1', '2', '0', '0')",
                [],
            )
            .unwrap();
        }
        assert_eq!(db.backfill_missing_usage_costs().unwrap(), 1);

        let conn = db.conn.lock().unwrap();
        let (pricing_model, total): (Option<String>, String) = conn
            .query_row(
                "SELECT pricing_model, total_cost_usd FROM proxy_request_logs",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(pricing_model.as_deref(), Some("brand-new-model"));
        assert_eq!(total, "2.000000");
    }

    /// 同步游标记下的字节位置，用来断言“这一轮到底从哪里续读”。
    fn cursor_byte_offset(db: &Database, path: &Path) -> Option<i64> {
        db.conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT last_byte_offset FROM session_log_sync WHERE file_path = ?1",
                rusqlite::params![format!("dsh:{}", path.to_string_lossy())],
                |row| row.get::<_, Option<i64>>(0),
            )
            .unwrap()
    }

    #[test]
    fn dsh_usage_preserves_timing_across_syncs_and_database_reopen() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        use std::io::Write;
        let open_db = |path: &Path| {
            let db = Database {
                conn: std::sync::Arc::new(std::sync::Mutex::new(
                    rusqlite::Connection::open(path).unwrap(),
                )),
                read_cache: Default::default(),
                log_count_cache: std::sync::Arc::new(std::sync::Mutex::new(None)),
                route_revisions: Default::default(),
            };
            db.create_tables().unwrap();
            db
        };
        for compressed in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let db_path = dir.path().join("usage.db");
            let db = open_db(&db_path);
            let root = dir.path().join("sessions");
            // Match the separators produced by read_dir, including in Windows cursor keys.
            let path = root
                .join("project")
                .join("session-test")
                .join(if compressed {
                    "session.v4.jsonl.zstd"
                } else {
                    "session.v4.jsonl"
                });
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let encode = |events: &[Value]| {
                if compressed {
                    frame(events)
                } else {
                    events
                        .iter()
                        .map(|event| format!("{event}\n"))
                        .collect::<String>()
                        .into_bytes()
                }
            };
            let start = 1_700_000_000_000;
            fs::write(&path, encode(&[header(), step_start(1, 1, start)])).unwrap();
            let initial = sync_dsh_usage_from(&db, &root).unwrap();
            assert!(initial.errors.is_empty(), "{:?}", initial.errors);
            assert_eq!(initial.files_scanned, 1);
            assert_eq!(initial.imported, 0);
            assert_eq!(
                cursor_byte_offset(&db, &path),
                Some(fs::metadata(&path).unwrap().len() as i64)
            );
            drop(db);
            let db = open_db(&db_path);
            let message = assistant_message(
                1,
                1,
                "split",
                start + 3000,
                "test-model",
                10,
                5,
                0,
                start + 200,
            );
            fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap()
                .write_all(&encode(&[message]))
                .unwrap();
            let result = sync_dsh_usage_from(&db, &root).unwrap();
            assert_eq!(result.imported, 1);
            assert_eq!(result.skipped, 0);
            let conn = db.conn.lock().unwrap();
            let timings: (i64, Option<i64>) = conn
                .query_row(
                    "SELECT latency_ms, first_token_ms FROM proxy_request_logs",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert_eq!(timings, (3000, Some(200)));
        }
    }

    /// 追加一条之后只读追加的那一段：把去重账本清空再同步，仍然只导入 1 条。
    /// （整份重读的话，账本一空就会把历史那几条再导一遍。）
    #[test]
    fn dsh_usage_resumes_from_the_cursor_instead_of_rescanning() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join("--proj--")
            .join("session-test")
            .join("session.v4.jsonl.zstd");
        fs::create_dir_all(path.parent().unwrap()).unwrap();

        let mut bytes = frame(&[
            header(),
            step_start(1, 1, 1_700_000_000_000),
            assistant_message(
                1,
                1,
                "m1",
                1_700_000_003_000,
                "deepseek-flash",
                100,
                50,
                900,
                1_700_000_000_200,
            ),
        ]);
        fs::write(&path, &bytes).unwrap();
        assert_eq!(sync_dsh_usage_from(&db, dir.path()).unwrap().imported, 1);
        assert_eq!(
            cursor_byte_offset(&db, &path),
            Some(bytes.len() as i64),
            "同步完整帧后游标应当停在文件末尾"
        );

        // 追加一帧，并把去重账本清空：只有真正只读增量时才仍然只导 1 条
        bytes.extend_from_slice(&frame(&[assistant_message(
            1,
            2,
            "m2",
            1_700_000_012_500,
            "deepseek-flash",
            20,
            10,
            1_000,
            1_700_000_010_300,
        )]));
        fs::write(&path, &bytes).unwrap();
        db.conn
            .lock()
            .unwrap()
            .execute("DELETE FROM session_usage_dedup", [])
            .unwrap();

        let second = sync_dsh_usage_from(&db, dir.path()).unwrap();
        assert_eq!(second.imported, 1, "只应导入追加的那一条");
        assert_eq!(row_count(&db), 2);
        assert_eq!(
            cursor_byte_offset(&db, &path),
            Some(bytes.len() as i64),
            "游标应当推进到新的文件末尾"
        );
    }

    /// 末尾写了一半的帧不能让游标越过它，否则那一帧永远不会被读。
    #[test]
    fn dsh_usage_cursor_stops_before_a_torn_tail_frame() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join("--proj--")
            .join("session-test")
            .join("session.v4.jsonl.zstd");
        fs::create_dir_all(path.parent().unwrap()).unwrap();

        let complete = frame(&[
            header(),
            step_start(1, 1, 1_700_000_000_000),
            assistant_message(
                1,
                1,
                "m1",
                1_700_000_003_000,
                "deepseek-flash",
                100,
                50,
                900,
                1_700_000_000_200,
            ),
        ]);
        let pending = frame(&[assistant_message(
            1,
            2,
            "m2",
            1_700_000_012_500,
            "deepseek-flash",
            20,
            10,
            1_000,
            1_700_000_010_300,
        )]);
        let mut bytes = complete.clone();
        bytes.extend_from_slice(&pending[..pending.len() / 2]);
        fs::write(&path, &bytes).unwrap();

        assert_eq!(sync_dsh_usage_from(&db, dir.path()).unwrap().imported, 1);
        assert_eq!(
            cursor_byte_offset(&db, &path),
            Some(complete.len() as i64),
            "游标必须停在完整帧的末尾"
        );

        // 半帧写完后接着读，导入新的一条
        bytes.extend_from_slice(&pending[pending.len() / 2..]);
        fs::write(&path, &bytes).unwrap();
        assert_eq!(sync_dsh_usage_from(&db, dir.path()).unwrap().imported, 1);
        assert_eq!(row_count(&db), 2);
    }

    /// 日志被重写（变短）时从头重扫，且不会把已经入过库的请求再导一遍。
    #[test]
    fn dsh_usage_rescans_a_truncated_log_without_duplicates() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join("--proj--")
            .join("session-test")
            .join("session.v4.jsonl");
        let header_event = header();
        write_lines(
            &path,
            &[
                header_event.clone(),
                step_start(1, 1, 1_700_000_000_000),
                assistant_message(
                    1,
                    1,
                    "m1",
                    1_700_000_003_000,
                    "deepseek-flash",
                    100,
                    50,
                    900,
                    1_700_000_000_200,
                ),
                step_start(1, 2, 1_700_000_010_000),
                assistant_message(
                    1,
                    2,
                    "m2",
                    1_700_000_012_500,
                    "deepseek-flash",
                    20,
                    10,
                    1_000,
                    1_700_000_010_300,
                ),
            ],
        );
        assert_eq!(sync_dsh_usage_from(&db, dir.path()).unwrap().imported, 2);

        // 用户把日志重写成更短的一份：保留 m1，去掉 m2
        write_lines(
            &path,
            &[
                header_event,
                step_start(1, 1, 1_700_000_000_000),
                assistant_message(
                    1,
                    1,
                    "m1",
                    1_700_000_003_000,
                    "deepseek-flash",
                    100,
                    50,
                    900,
                    1_700_000_000_200,
                ),
            ],
        );
        let rewritten = sync_dsh_usage_from(&db, dir.path()).unwrap();
        assert_eq!(rewritten.imported, 0, "重写后不该重复导入");
        assert_eq!(rewritten.skipped, 1);
        assert_eq!(row_count(&db), 2);
    }

    #[test]
    fn dsh_usage_reports_missing_session_root_as_empty() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("does-not-exist");
        let result = sync_dsh_usage_from(&db, &missing).unwrap();
        assert_eq!(result.files_scanned, 0);
        assert_eq!(result.imported, 0);
        assert!(result.errors.is_empty());
    }

    #[test]
    fn dsh_usage_counts_a_forked_message_only_once() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let parent = dir
            .path()
            .join("--proj--")
            .join("session-parent")
            .join("session.v4.jsonl");
        write_lines(
            &parent,
            &[
                header(),
                step_start(1, 1, 1_700_000_000_000),
                assistant_message(
                    1,
                    1,
                    "m1",
                    1_700_000_003_000,
                    "deepseek-flash",
                    100,
                    50,
                    900,
                    1_700_000_000_200,
                ),
            ],
        );

        // 分叉会话：父会话的前缀被原样抄进新日志（header.seedLength），m1 因此出现两次。
        let forked = dir
            .path()
            .join("--proj--")
            .join("session-fork")
            .join("session.v4.jsonl");
        let mut seed_header = header();
        seed_header["seedLength"] = json!(3);
        write_lines(
            &forked,
            &[
                seed_header,
                step_start(1, 1, 1_700_000_000_000),
                assistant_message(
                    1,
                    1,
                    "m1",
                    1_700_000_003_000,
                    "deepseek-flash",
                    100,
                    50,
                    900,
                    1_700_000_000_200,
                ),
                step_start(1, 2, 1_700_000_010_000),
                assistant_message(
                    1,
                    2,
                    "m2",
                    1_700_000_012_500,
                    "deepseek-flash",
                    20,
                    10,
                    1_000,
                    1_700_000_010_300,
                ),
            ],
        );

        let result = sync_dsh_usage_from(&db, dir.path()).unwrap();
        assert_eq!(result.imported, 2);
        assert_eq!(result.skipped, 1);
        assert_eq!(row_count(&db), 2);
    }

    fn register_dsh_provider(db: &Database, id: &str) {
        db.conn
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO providers (id, app_type, name, settings_config) VALUES (?1, ?2, ?3, '{}')",
                rusqlite::params![id, DSH_APP_TYPE, id],
            )
            .unwrap();
    }

    fn provider_row(db: &Database, request_id: &str) -> (String, String, String, i64, i64) {
        db.conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT provider_id, provider_type, data_source, input_tokens, output_tokens
                   FROM proxy_request_logs WHERE request_id = ?1",
                rusqlite::params![request_id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .unwrap()
    }

    #[test]
    fn dsh_usage_attributes_registered_providers_from_session_route_keys() {
        let db = Database::memory().unwrap();
        let tx_provider = "535c192e-bc65-4b54-8df0-fc5c953c92ec";
        register_dsh_provider(&db, "tx");
        register_dsh_provider(&db, tx_provider);
        // 即使真有一张卡叫这个名字，账号 OAuth 路由也应继续单独归类。
        register_dsh_provider(&db, DSH_ACCOUNT_ROUTE);
        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join("project/session-attribution/session.v4.jsonl");
        let base = 1_700_000_000_000i64;
        let mut tx_message =
            assistant_message(1, 1, "m-tx", base, "deepseek-flash", 11, 3, 5, base + 10);
        tx_message["data"]["message"]["source"]["provider"] = json!("tx");
        let mut uuid_message = assistant_message(
            1,
            2,
            "m-uuid",
            base + 1000,
            "gemini-4-hydrogen",
            13,
            4,
            6,
            base + 1010,
        );
        uuid_message["data"]["message"]["source"]["provider"] = json!(tx_provider);
        let mut unknown_message = assistant_message(
            1,
            3,
            "m-unknown",
            base + 2000,
            "deepseek-chat",
            17,
            5,
            7,
            base + 2010,
        );
        unknown_message["data"]["message"]["source"]["provider"] = json!("not-configured");
        let events = vec![
            header(),
            assistant_message(
                1,
                0,
                "m-account",
                base - 1000,
                "deepseek-flash",
                19,
                6,
                8,
                base - 990,
            ),
            tx_message,
            uuid_message,
            unknown_message,
            compaction_summary(
                "c-tx",
                base + 3000,
                "tx",
                Some(json!({"inputTokens":23,"outputTokens":7})),
            ),
        ];
        write_lines(&path, &events);

        let first = sync_dsh_usage_from(&db, dir.path()).unwrap();
        assert_eq!(first.imported, 5);
        assert!(first.errors.is_empty(), "{:?}", first.errors);
        assert_eq!(
            provider_row(&db, "dsh:m-account"),
            (
                DSH_ACCOUNT_PROVIDER_ID.into(),
                DSH_ACCOUNT_PROVIDER_TYPE.into(),
                DSH_DATA_SOURCE.into(),
                19,
                6
            )
        );
        assert_eq!(
            provider_row(&db, "dsh:m-tx"),
            ("tx".into(), "tx".into(), DSH_DATA_SOURCE.into(), 11, 3)
        );
        assert_eq!(
            provider_row(&db, "dsh:m-uuid"),
            (
                tx_provider.into(),
                tx_provider.into(),
                DSH_DATA_SOURCE.into(),
                13,
                4
            )
        );
        // 未登记的路由键不伪装成某张已有供应商卡；仍保留原键，等以后登记时自动认领。
        assert_eq!(
            provider_row(&db, "dsh:m-unknown"),
            (
                DSH_PROVIDER_ID.into(),
                "not-configured".into(),
                DSH_DATA_SOURCE.into(),
                17,
                5
            )
        );
        assert_eq!(
            provider_row(&db, "dsh:compaction:c-tx"),
            ("tx".into(), "tx".into(), DSH_DATA_SOURCE.into(), 23, 7)
        );
    }

    #[test]
    fn dsh_legacy_placeholder_rows_are_repaired_without_recounting() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("project/session-legacy/session.v4.jsonl");
        let base = 1_700_000_000_000i64;
        let mut message = assistant_message(
            1,
            1,
            "m-legacy",
            base,
            "deepseek-v4.1-flash",
            101,
            41,
            17,
            base + 10,
        );
        message["data"]["message"]["source"]["provider"] = json!("tx");
        write_lines(&path, &[header(), message]);
        assert_eq!(sync_dsh_usage_from(&db, dir.path()).unwrap().imported, 1);

        // 模拟新版上游的通用解析器：真实路由键被丢弃，只剩通用占位符和旧版游标状态。
        {
            let conn = db.conn.lock().unwrap();
            conn.execute(
                "UPDATE proxy_request_logs SET provider_id = ?1, provider_type = ?2 WHERE request_id = 'dsh:m-legacy'",
                rusqlite::params![DSH_PROVIDER_ID, DSH_PROVIDER_TYPE],
            ).unwrap();
            conn.execute(
                "UPDATE session_log_sync SET parser_state = '[]' WHERE file_path LIKE 'dsh:%'",
                [],
            )
            .unwrap();
        }
        register_dsh_provider(&db, "tx");

        let replay = sync_dsh_usage_from(&db, dir.path()).unwrap();
        assert_eq!(
            (replay.files_scanned, replay.imported, replay.skipped),
            (1, 0, 1)
        );
        assert_eq!(
            provider_row(&db, "dsh:m-legacy"),
            ("tx".into(), "tx".into(), DSH_DATA_SOURCE.into(), 101, 41)
        );
        assert_eq!(row_count(&db), 1);

        // 修复后的游标是新版本；同一份未变化日志不再重放，也不会退回占位符。
        let idle = sync_dsh_usage_from(&db, dir.path()).unwrap();
        assert_eq!((idle.files_scanned, idle.imported, idle.skipped), (0, 0, 0));
        assert_eq!(provider_row(&db, "dsh:m-legacy").0, "tx");
    }

    #[test]
    fn dsh_unregistered_route_key_is_claimed_after_provider_is_added() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("project/session-later/session.v4.jsonl");
        let base = 1_700_000_000_000i64;
        let mut message = assistant_message(1, 1, "m-later", base, "glm-5.2", 31, 12, 3, base + 10);
        message["data"]["message"]["source"]["provider"] = json!("future-relay");
        write_lines(&path, &[header(), message]);
        assert_eq!(sync_dsh_usage_from(&db, dir.path()).unwrap().imported, 1);
        assert_eq!(
            provider_row(&db, "dsh:m-later"),
            (
                DSH_PROVIDER_ID.into(),
                "future-relay".into(),
                DSH_DATA_SOURCE.into(),
                31,
                12
            )
        );

        register_dsh_provider(&db, "future-relay");
        let backfill = sync_dsh_usage_from(&db, dir.path()).unwrap();
        assert_eq!((backfill.files_scanned, backfill.imported), (0, 0));
        assert_eq!(
            provider_row(&db, "dsh:m-later"),
            (
                "future-relay".into(),
                "future-relay".into(),
                DSH_DATA_SOURCE.into(),
                31,
                12
            )
        );
    }
    #[test]
    #[serial]
    fn dsh_usage_reads_session_root_from_env_override() {
        let dir = tempfile::tempdir().unwrap();
        let previous = std::env::var_os("DSH_HOME");
        set_dsh_home(Some(dir.path().as_os_str()));
        assert_eq!(dsh_sessions_root(), dir.path().join("sessions"));
        set_dsh_home(previous.as_deref());
    }

    /// 单元测试并行跑，只在本测试内部改这个变量，并在结束时还原。
    fn set_dsh_home(value: Option<&std::ffi::OsStr>) {
        match value {
            Some(value) => std::env::set_var("DSH_HOME", value),
            None => std::env::remove_var("DSH_HOME"),
        }
    }
}
