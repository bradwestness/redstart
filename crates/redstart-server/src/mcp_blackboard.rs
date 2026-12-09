use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Row, SqlitePool};

use crate::db::ServerDb;
use crate::fleet_store::now_epoch_secs;
use crate::mcp::McpContext;

const MAX_BOARD_ENTRIES: i64 = 500;
const MAX_ENTRY_BYTES: usize = 16 * 1024;

/// A single entry on the multi-agent shared blackboard.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlackboardEntry {
    pub seq: i64,
    pub board: String,
    pub key: String,
    pub author: String,
    pub content: String,
    pub tags: Vec<String>,
    pub updated_at: i64,
}

/// Creates the `shared_blackboard` SQLite table.
pub async fn migrate_blackboard_table(pool: &SqlitePool) -> Result<()> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS shared_blackboard (
            seq INTEGER PRIMARY KEY AUTOINCREMENT,
            board TEXT NOT NULL,
            entry_key TEXT NOT NULL,
            author TEXT NOT NULL,
            content TEXT NOT NULL,
            tags TEXT NOT NULL DEFAULT '',
            updated_at INTEGER NOT NULL,
            UNIQUE(board, entry_key)
        )",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_shared_blackboard_board_seq
         ON shared_blackboard(board, seq)",
    )
    .execute(pool)
    .await?;
    Ok(())
}

fn validate_board_token(raw: &str, field: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 96 {
        return Err(format!("`{field}` must be 1..=96 characters"));
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '/' | '-'))
    {
        return Err(format!(
            "`{field}` contains invalid characters (allowed: A-Z, a-z, 0-9, . _ : / -)"
        ));
    }
    Ok(trimmed.to_owned())
}

/// MCP handler for `shared_blackboard`.
pub async fn handle_shared_blackboard(
    args: &Value,
    ctx: &McpContext<'_>,
) -> Result<String, String> {
    let db = ctx
        .db
        .ok_or_else(|| "database unavailable for shared_blackboard".to_owned())?;
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            "missing required `action` argument ('post', 'read', 'delete', or 'list_boards')"
                .to_owned()
        })?;
    match action {
        "post" => handle_blackboard_post(db, args).await,
        "read" => handle_blackboard_read(db, args).await,
        "delete" => handle_blackboard_delete(db, args).await,
        "list_boards" => handle_blackboard_list_boards(db).await,
        other => Err(format!(
            "unsupported shared_blackboard action `{other}` (expected 'post', 'read', 'delete', or 'list_boards')"
        )),
    }
}

struct ParsedBlackboardPost {
    board: String,
    key: String,
    author: String,
    content: String,
    tags: Vec<String>,
}

fn parse_blackboard_post(args: &Value) -> Result<ParsedBlackboardPost, String> {
    let board = validate_board_token(
        args.get("board")
            .and_then(Value::as_str)
            .unwrap_or("default"),
        "board",
    )?;
    let key = validate_board_token(
        args.get("key")
            .and_then(Value::as_str)
            .ok_or_else(|| "missing required `key` argument".to_owned())?,
        "key",
    )?;
    let content = args
        .get("content")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing required `content` argument".to_owned())?;
    if content.len() > MAX_ENTRY_BYTES {
        return Err(format!(
            "blackboard content exceeds {MAX_ENTRY_BYTES} byte limit"
        ));
    }
    let author: String = args
        .get("author")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("agent")
        .chars()
        .take(64)
        .collect();
    let tags: Vec<String> = args
        .get("tags")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .take(12)
                .map(|s| s.chars().take(32).collect::<String>())
                .collect()
        });
    Ok(ParsedBlackboardPost {
        board,
        key,
        author,
        content: content.to_owned(),
        tags,
    })
}

async fn handle_blackboard_post(db: &ServerDb, args: &Value) -> Result<String, String> {
    let post = parse_blackboard_post(args)?;
    let tags_csv = post.tags.join(",");
    let now = now_epoch_secs();

    let mut tx = db
        .pool()
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|e| format!("failed starting blackboard transaction: {e}"))?;
    let existing: Option<i64> =
        sqlx::query_scalar("SELECT seq FROM shared_blackboard WHERE board = ?1 AND entry_key = ?2")
            .bind(&post.board)
            .bind(&post.key)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| format!("failed checking blackboard entry: {e}"))?;
    if existing.is_none() {
        let count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM shared_blackboard WHERE board = ?1")
                .bind(&post.board)
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| format!("failed counting blackboard entries: {e}"))?;
        if count >= MAX_BOARD_ENTRIES {
            return Err(format!(
                "blackboard `{}` reached limit of {MAX_BOARD_ENTRIES} entries; delete old keys first",
                post.board
            ));
        }
    }
    sqlx::query(
        "INSERT OR REPLACE INTO shared_blackboard (board, entry_key, author, content, tags, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )
    .bind(&post.board)
    .bind(&post.key)
    .bind(&post.author)
    .bind(&post.content)
    .bind(&tags_csv)
    .bind(now)
    .execute(&mut *tx)
    .await
    .map_err(|e| format!("failed posting to blackboard: {e}"))?;

    let seq: i64 =
        sqlx::query_scalar("SELECT seq FROM shared_blackboard WHERE board = ?1 AND entry_key = ?2")
            .bind(&post.board)
            .bind(&post.key)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| format!("failed reading posted blackboard seq: {e}"))?;
    tx.commit()
        .await
        .map_err(|e| format!("failed committing blackboard entry: {e}"))?;

    let entry = BlackboardEntry {
        seq,
        board: post.board,
        key: post.key,
        author: post.author,
        content: post.content,
        tags: post.tags,
        updated_at: now,
    };
    serde_json::to_string_pretty(&entry).map_err(|e| e.to_string())
}

async fn handle_blackboard_read(db: &ServerDb, args: &Value) -> Result<String, String> {
    let board = validate_board_token(
        args.get("board")
            .and_then(Value::as_str)
            .unwrap_or("default"),
        "board",
    )?;
    let since_seq = args
        .get("since_seq")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        .max(0);
    let limit = args
        .get("limit")
        .and_then(Value::as_i64)
        .unwrap_or(50)
        .clamp(1, 200);
    let rows = sqlx::query(
        "SELECT seq, board, entry_key, author, content, tags, updated_at
         FROM shared_blackboard
         WHERE board = ?1 AND seq > ?2
         ORDER BY seq ASC
         LIMIT ?3",
    )
    .bind(&board)
    .bind(since_seq)
    .bind(limit)
    .fetch_all(db.pool())
    .await
    .map_err(|e| format!("failed reading blackboard: {e}"))?;

    let entries: Vec<BlackboardEntry> = rows
        .into_iter()
        .map(|row| {
            let raw_tags: String = row.get("tags");
            let tags = raw_tags
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .collect();
            BlackboardEntry {
                seq: row.get("seq"),
                board: row.get("board"),
                key: row.get("entry_key"),
                author: row.get("author"),
                content: row.get("content"),
                tags,
                updated_at: row.get("updated_at"),
            }
        })
        .collect();
    let latest_seq = entries.last().map_or(since_seq, |e| e.seq);
    serde_json::to_string_pretty(&json!({
        "board": board,
        "count": entries.len(),
        "latest_seq": latest_seq,
        "entries": entries
    }))
    .map_err(|e| e.to_string())
}

async fn handle_blackboard_delete(db: &ServerDb, args: &Value) -> Result<String, String> {
    let board = validate_board_token(
        args.get("board")
            .and_then(Value::as_str)
            .unwrap_or("default"),
        "board",
    )?;
    let key = validate_board_token(
        args.get("key")
            .and_then(Value::as_str)
            .ok_or_else(|| "missing required `key` argument".to_owned())?,
        "key",
    )?;
    let res = sqlx::query("DELETE FROM shared_blackboard WHERE board = ?1 AND entry_key = ?2")
        .bind(&board)
        .bind(&key)
        .execute(db.pool())
        .await
        .map_err(|e| format!("failed deleting blackboard entry: {e}"))?;
    serde_json::to_string_pretty(&json!({
        "deleted": res.rows_affected() > 0,
        "board": board,
        "key": key
    }))
    .map_err(|e| e.to_string())
}

async fn handle_blackboard_list_boards(db: &ServerDb) -> Result<String, String> {
    let rows = sqlx::query(
        "SELECT board, COUNT(*) AS entry_count, MAX(seq) AS latest_seq, MAX(updated_at) AS updated_at
         FROM shared_blackboard
         GROUP BY board
         ORDER BY updated_at DESC
         LIMIT 64",
    )
    .fetch_all(db.pool())
    .await
    .map_err(|e| format!("failed listing blackboards: {e}"))?;
    let boards: Vec<Value> = rows
        .into_iter()
        .map(|row| {
            json!({
                "board": row.get::<String, _>("board"),
                "entry_count": row.get::<i64, _>("entry_count"),
                "latest_seq": row.get::<i64, _>("latest_seq"),
                "updated_at": row.get::<i64, _>("updated_at"),
            })
        })
        .collect();
    serde_json::to_string_pretty(&json!({
        "count": boards.len(),
        "boards": boards
    }))
    .map_err(|e| e.to_string())
}

/// Lists `shared_blackboard` entries whose `board` equals `prefix` or whose `entry_key` starts
/// with `prefix`, ordered chronologically for durable DAG parent wake prompts.
pub async fn list_blackboard_entries_by_prefix(
    pool: &SqlitePool,
    prefix: &str,
    limit: usize,
) -> Result<Vec<BlackboardEntry>> {
    let trimmed = prefix.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let escaped = trimmed
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    let like_pat = format!("{escaped}%");
    let lim = i64::try_from(limit.clamp(1, 32)).unwrap_or(16);
    let rows = sqlx::query(
        "SELECT seq, board, entry_key, author, content, tags, updated_at
         FROM shared_blackboard
         WHERE board = ?1 OR entry_key LIKE ?2 ESCAPE '\\'
         ORDER BY seq ASC
         LIMIT ?3",
    )
    .bind(trimmed)
    .bind(&like_pat)
    .bind(lim)
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|row| {
            let raw_tags: String = row.get("tags");
            let tags = raw_tags
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .collect();
            BlackboardEntry {
                seq: row.get("seq"),
                board: row.get("board"),
                key: row.get("entry_key"),
                author: row.get("author"),
                content: row.get("content"),
                tags,
                updated_at: row.get("updated_at"),
            }
        })
        .collect())
}
