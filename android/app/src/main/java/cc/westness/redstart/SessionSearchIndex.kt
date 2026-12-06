package cc.westness.redstart

import android.content.ContentValues
import android.content.Context
import android.database.sqlite.SQLiteDatabase
import android.database.sqlite.SQLiteOpenHelper

/**
 * Lightweight on-device SQLite FTS4 full-text index of conversation turns.
 * Automatically populated whenever a session is loaded or receives live messages,
 * enabling instant offline search across message bodies with snippet previews.
 */
class SessionSearchIndex(context: Context) :
    SQLiteOpenHelper(context, DB_NAME, null, DB_VERSION) {

    private val dbLock = Any()

    @Volatile
    private var closed = false

    override fun onCreate(db: SQLiteDatabase) {
        db.execSQL(
            """
            CREATE VIRTUAL TABLE IF NOT EXISTS session_turns USING fts4(
                session_id,
                sender,
                body,
                tokenize=unicode61
            )
            """.trimIndent(),
        )
        db.execSQL(
            """
            CREATE TABLE IF NOT EXISTS indexed_sessions (
                session_id TEXT PRIMARY KEY,
                indexed_at INTEGER NOT NULL
            )
            """.trimIndent(),
        )
    }

    override fun onUpgrade(db: SQLiteDatabase, oldVersion: Int, newVersion: Int) {
        if (oldVersion < 2) {
            db.execSQL(
                """
                CREATE TABLE IF NOT EXISTS indexed_sessions (
                    session_id TEXT PRIMARY KEY,
                    indexed_at INTEGER NOT NULL
                )
                """.trimIndent(),
            )
        }
    }

    override fun close() {
        synchronized(dbLock) {
            if (closed) return
            closed = true
            runCatching { super.close() }
        }
    }

    fun getIndexedSessionIds(): Set<String> = synchronized(dbLock) {
        if (closed) return emptySet()
        val out = HashSet<String>()
        runCatching {
            readableDatabase.rawQuery("SELECT session_id FROM indexed_sessions", null).use { cursor ->
                while (cursor.moveToNext()) {
                    cursor.getString(0)?.let(out::add)
                }
            }
        }
        out
    }

    /**
     * Replaces all indexed turns for [sessionId] in a single transaction.
     */
    fun indexSession(sessionId: String, items: List<TimelineItem>) {
        val pairs = items.mapNotNull { item ->
            if (item is TimelineItem.Chat && item.body.isNotBlank()) {
                item.sender to item.body
            } else {
                null
            }
        }
        indexSessionMessages(sessionId, pairs)
    }

    /**
     * Replaces all indexed `(sender, body)` pairs for [sessionId] and marks it as indexed.
     */
    fun indexSessionMessages(sessionId: String, messages: List<Pair<String, String>>) {
        if (sessionId.isBlank()) return
        synchronized(dbLock) {
            if (closed) return
            runCatching {
                val db = writableDatabase
                db.beginTransaction()
                try {
                    db.delete("session_turns", "session_id = ?", arrayOf(sessionId))
                    messages.forEach { (sender, body) ->
                        if (body.isNotBlank()) {
                            val values = ContentValues().apply {
                                put("session_id", sessionId)
                                put("sender", sender)
                                put("body", body.take(MAX_BODY_CHARS))
                            }
                            db.insert("session_turns", null, values)
                        }
                    }
                    val marker = ContentValues().apply {
                        put("session_id", sessionId)
                        put("indexed_at", System.currentTimeMillis())
                    }
                    db.insertWithOnConflict(
                        "indexed_sessions",
                        null,
                        marker,
                        SQLiteDatabase.CONFLICT_REPLACE,
                    )
                    db.setTransactionSuccessful()
                } finally {
                    runCatching { db.endTransaction() }
                }
            }
        }
    }

    /**
     * Searches indexed conversation bodies and returns a map of `sessionId -> snippet`.
     */
    fun search(rawQuery: String, limit: Int = 30): Map<String, String> {
        val ftsQuery = buildFtsQuery(rawQuery) ?: return emptyMap()
        return synchronized(dbLock) {
            if (closed) return emptyMap()
            val results = LinkedHashMap<String, String>()
            runCatching {
                val db = readableDatabase
                db.rawQuery(
                    """
                    SELECT session_id, snippet(session_turns, '', '', '…', 2, 14)
                    FROM session_turns
                    WHERE body MATCH ?
                    LIMIT ?
                    """.trimIndent(),
                    arrayOf(ftsQuery, (limit * 2).toString()),
                ).use { cursor ->
                    while (cursor.moveToNext() && results.size < limit) {
                        val sid = cursor.getString(0) ?: continue
                        val snippet = cursor.getString(1)
                            ?.replace(Regex("\\s+"), " ")
                            ?.trim()
                            .orEmpty()
                        if (sid !in results && snippet.isNotEmpty()) {
                            results[sid] = snippet
                        }
                    }
                }
            }
            results
        }
    }

    companion object {
        private const val DB_NAME = "redstart_search.db"
        private const val DB_VERSION = 2
        private const val MAX_BODY_CHARS = 8_000
    }
}

/**
 * Converts free-form user input into a safe FTS4 prefix query (stripping syntax operators).
 */
internal fun buildFtsQuery(raw: String): String? {
    val tokens = raw
        .lowercase()
        .split(Regex("[^\\p{L}\\p{N}_]+"))
        .map { it.trim() }
        .filter { it.length >= 2 }
        .distinct()
        .take(6)
    if (tokens.isEmpty()) return null
    return tokens.joinToString(" ") { "$it*" }
}
