package cc.westness.redstart

import android.content.ContentValues
import android.content.Context
import android.database.sqlite.SQLiteDatabase
import android.database.sqlite.SQLiteOpenHelper
import android.util.Log

/**
 * Lightweight on-device SQLite FTS4 full-text index of conversation turns, scoped by `host_id`
 * so offline search results and indexing state never bleed across saved Redstart hosts.
 */
class SessionSearchIndex(
    context: Context,
    private val legacyMigrationHostId: String = DEFAULT_HOST_ID,
    private val onSchemaV3Ready: (() -> Unit)? = null,
) : SQLiteOpenHelper(context, DB_NAME, null, DB_VERSION) {

    private val dbLock = Any()

    @Volatile
    private var closed = false

    override fun onCreate(db: SQLiteDatabase) {
        createSchemaV3(db)
    }

    override fun onOpen(db: SQLiteDatabase) {
        super.onOpen(db)
        if (db.version >= DB_VERSION) {
            onSchemaV3Ready?.invoke()
        }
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
        if (oldVersion < 3) {
            migrateToV3(db)
        }
        if (oldVersion < 4) {
            migrateToV4(db)
        }
    }

    private fun createSchemaV3(db: SQLiteDatabase) {
        db.execSQL(
            """
            CREATE VIRTUAL TABLE IF NOT EXISTS session_turns USING fts4(
                host_id,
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
                host_id TEXT NOT NULL,
                session_id TEXT NOT NULL,
                indexed_at INTEGER NOT NULL,
                title TEXT,
                cwd TEXT,
                PRIMARY KEY (host_id, session_id)
            )
            """.trimIndent(),
        )
    }

    private fun migrateToV4(db: SQLiteDatabase) {
        if (!columnExists(db, "indexed_sessions", "title")) {
            db.execSQL("ALTER TABLE indexed_sessions ADD COLUMN title TEXT")
        }
        if (!columnExists(db, "indexed_sessions", "cwd")) {
            db.execSQL("ALTER TABLE indexed_sessions ADD COLUMN cwd TEXT")
        }
    }

    private fun columnExists(db: SQLiteDatabase, tableName: String, columnName: String): Boolean =
        db.rawQuery("PRAGMA table_info($tableName)", null).use { cursor ->
            while (cursor.moveToNext()) {
                if (cursor.getString(1) == columnName) return true
            }
            false
        }

    private fun tableExists(db: SQLiteDatabase, tableName: String): Boolean =
        db.rawQuery(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ? LIMIT 1",
            arrayOf(tableName),
        ).use { cursor -> cursor.moveToFirst() }

    private fun migrateToV3(db: SQLiteDatabase) {
        val tagHostId = legacyMigrationHostId.trim().ifBlank { DEFAULT_HOST_ID }
        // 1. Migrate indexed_sessions preserving existing markers under tagHostId.
        val hadLegacyIndexed = tableExists(db, "indexed_sessions")
        if (hadLegacyIndexed) {
            db.execSQL("ALTER TABLE indexed_sessions RENAME TO indexed_sessions_v2")
        }
        db.execSQL(
            """
            CREATE TABLE indexed_sessions (
                host_id TEXT NOT NULL,
                session_id TEXT NOT NULL,
                indexed_at INTEGER NOT NULL,
                PRIMARY KEY (host_id, session_id)
            )
            """.trimIndent(),
        )
        if (hadLegacyIndexed) {
            db.execSQL(
                "INSERT OR IGNORE INTO indexed_sessions (host_id, session_id, indexed_at) " +
                    "SELECT ?, session_id, indexed_at FROM indexed_sessions_v2",
                arrayOf(tagHostId),
            )
            db.execSQL("DROP TABLE indexed_sessions_v2")
        }

        // 2. Rebuild session_turns FTS4 virtual table purely in SQLite inside onUpgrade's
        //    transaction so any SQLite error propagates and rolls back atomically without data loss.
        val hadLegacyTurns = tableExists(db, "session_turns")
        if (hadLegacyTurns) {
            db.execSQL("ALTER TABLE session_turns RENAME TO session_turns_v2")
        }
        db.execSQL(
            """
            CREATE VIRTUAL TABLE session_turns USING fts4(
                host_id,
                session_id,
                sender,
                body,
                tokenize=unicode61
            )
            """.trimIndent(),
        )
        if (hadLegacyTurns) {
            db.execSQL(
                "INSERT INTO session_turns (host_id, session_id, sender, body) " +
                    "SELECT ?, session_id, COALESCE(sender, ''), substr(body, 1, $MAX_BODY_CHARS) " +
                    "FROM session_turns_v2 " +
                    "WHERE session_id IS NOT NULL AND trim(COALESCE(body, '')) != ''",
                arrayOf(tagHostId),
            )
            db.execSQL("DROP TABLE session_turns_v2")
        }
    }

    override fun close() {
        synchronized(dbLock) {
            if (closed) return
            closed = true
            runCatching { super.close() }
        }
    }

    fun getIndexedSessionIds(hostId: String = DEFAULT_HOST_ID): Set<String> = synchronized(dbLock) {
        if (closed) return emptySet()
        val scopedHost = normalizeHostKey(hostId)
        val out = HashSet<String>()
        runCatching {
            readableDatabase.rawQuery(
                "SELECT session_id FROM indexed_sessions WHERE host_id = ?",
                arrayOf(scopedHost),
            ).use { cursor ->
                while (cursor.moveToNext()) {
                    cursor.getString(0)?.let(out::add)
                }
            }
        }
        out
    }

    /**
     * Replaces all indexed turns for ([hostId], [sessionId]) in a single transaction.
     */
    fun indexSession(
        sessionId: String,
        items: List<TimelineItem>,
        hostId: String = DEFAULT_HOST_ID,
        title: String? = null,
        cwd: String? = null,
    ) {
        val pairs = items.mapNotNull { item ->
            if (item is TimelineItem.Chat && item.body.isNotBlank()) {
                item.sender to item.body
            } else {
                null
            }
        }
        indexSessionMessages(sessionId, pairs, hostId, title = title, cwd = cwd)
    }

    /**
     * Replaces all indexed `(sender, body)` pairs for ([hostId], [sessionId]) and marks it indexed.
     */
    fun indexSessionMessages(
        sessionId: String,
        messages: List<Pair<String, String>>,
        hostId: String = DEFAULT_HOST_ID,
        title: String? = null,
        cwd: String? = null,
    ) {
        if (sessionId.isBlank()) return
        val scopedHost = normalizeHostKey(hostId)
        val cleanTitle = title?.trim()?.ifEmpty { null }
        val cleanCwd = cwd?.trim()?.ifEmpty { null }
        synchronized(dbLock) {
            if (closed) return
            runCatching {
                val db = writableDatabase
                db.beginTransaction()
                try {
                    db.delete(
                        "session_turns",
                        "host_id = ? AND session_id = ?",
                        arrayOf(scopedHost, sessionId),
                    )
                    messages.forEach { (sender, body) ->
                        if (body.isNotBlank()) {
                            val values = ContentValues().apply {
                                put("host_id", scopedHost)
                                put("session_id", sessionId)
                                put("sender", sender)
                                put("body", body.take(MAX_BODY_CHARS))
                            }
                            db.insert("session_turns", null, values)
                        }
                    }
                    val nowMs = System.currentTimeMillis()
                    db.execSQL(
                        "INSERT OR IGNORE INTO indexed_sessions (host_id, session_id, indexed_at, title, cwd) VALUES (?, ?, ?, ?, ?)",
                        arrayOf<Any?>(scopedHost, sessionId, nowMs, cleanTitle, cleanCwd),
                    )
                    db.execSQL(
                        "UPDATE indexed_sessions SET indexed_at = ?, title = COALESCE(?, title), cwd = COALESCE(?, cwd) WHERE host_id = ? AND session_id = ?",
                        arrayOf<Any?>(nowMs, cleanTitle, cleanCwd, scopedHost, sessionId),
                    )
                    db.setTransactionSuccessful()
                } finally {
                    runCatching { db.endTransaction() }
                }
            }.onFailure { err ->
                Log.w(TAG, "Failed indexing session $sessionId for host $scopedHost", err)
            }
        }
    }

    /**
     * Searches indexed conversation bodies for [hostId] and returns `sessionId -> snippet`.
     */
    fun search(
        rawQuery: String,
        limit: Int = 30,
        hostId: String = DEFAULT_HOST_ID,
    ): Map<String, String> {
        val ftsQuery = buildFtsQuery(rawQuery) ?: return emptyMap()
        val scopedHost = normalizeHostKey(hostId)
        return synchronized(dbLock) {
            if (closed) return emptyMap()
            val results = LinkedHashMap<String, String>()
            runCatching {
                val db = readableDatabase
                db.rawQuery(
                    """
                    SELECT session_id, snippet(session_turns, '', '', '…', 3, 14)
                    FROM session_turns
                    WHERE host_id = ? AND body MATCH ?
                    LIMIT ?
                    """.trimIndent(),
                    arrayOf(scopedHost, ftsQuery, (limit * 2).toString()),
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

    /**
     * Searches indexed conversation bodies across ALL saved hosts on-device for offline federated search.
     */
    fun searchAllHosts(rawQuery: String, limit: Int = 30): List<LocalFleetSearchHit> {
        val ftsQuery = buildFtsQuery(rawQuery) ?: return emptyList()
        return synchronized(dbLock) {
            if (closed) return emptyList()
            val seen = HashSet<String>()
            val results = ArrayList<LocalFleetSearchHit>()
            runCatching {
                val db = readableDatabase
                db.rawQuery(
                    """
                    SELECT t.host_id, t.session_id, snippet(session_turns, '', '', '…', 3, 14),
                           i.title, i.cwd
                    FROM session_turns t
                    LEFT JOIN indexed_sessions i
                        ON i.host_id = t.host_id AND i.session_id = t.session_id
                    WHERE t.body MATCH ?
                    LIMIT ?
                    """.trimIndent(),
                    arrayOf(ftsQuery, (limit * 2).toString()),
                ).use { cursor ->
                    while (cursor.moveToNext() && results.size < limit) {
                        val hid = cursor.getString(0) ?: continue
                        val sid = cursor.getString(1) ?: continue
                        val key = "$hid\u0000$sid"
                        val snippet = cursor.getString(2)
                            ?.replace(Regex("\\s+"), " ")
                            ?.trim()
                            .orEmpty()
                        val title = cursor.getString(3)?.trim()?.ifEmpty { null }
                        val cwd = cursor.getString(4)?.trim()?.ifEmpty { null }
                        if (snippet.isNotEmpty() && seen.add(key)) {
                            results.add(
                                LocalFleetSearchHit(
                                    hostId = hid,
                                    sessionId = sid,
                                    snippet = snippet,
                                    title = title,
                                    cwd = cwd,
                                ),
                            )
                        }
                    }
                }
            }
            results
        }
    }

    /**
     * Removes all indexed conversation turns and markers belonging to [hostId] (called on host deletion).
     */
    fun clearHost(hostId: String) {
        val scopedHost = normalizeHostKey(hostId)
        synchronized(dbLock) {
            if (closed) return
            runCatching {
                val db = writableDatabase
                db.beginTransaction()
                try {
                    db.delete("session_turns", "host_id = ?", arrayOf(scopedHost))
                    db.delete("indexed_sessions", "host_id = ?", arrayOf(scopedHost))
                    db.setTransactionSuccessful()
                } finally {
                    runCatching { db.endTransaction() }
                }
            }
        }
    }

    private fun normalizeHostKey(raw: String): String = raw.trim().ifBlank { DEFAULT_HOST_ID }

    companion object {
        private const val TAG = "SessionSearchIndex"
        private const val DB_NAME = "redstart_search.db"
        private const val DB_VERSION = 4
        private const val MAX_BODY_CHARS = 8_000
        const val DEFAULT_HOST_ID = "_default"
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
