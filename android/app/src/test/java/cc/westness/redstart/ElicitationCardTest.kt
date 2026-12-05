package cc.westness.redstart

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import uniffi.redstart_core.ElicitationFieldInfo
import uniffi.redstart_core.ElicitationOptionInfo

@RunWith(RobolectricTestRunner::class)
class ElicitationCardTest {
    @Test
    fun validatesSafeElicitationUris() {
        assertTrue(isSafeElicitationUri("https://github.com/login/device"))
        assertTrue(isSafeElicitationUri("http://127.0.0.1:8080/callback"))
        assertFalse(isSafeElicitationUri("javascript:alert(1)"))
        assertFalse(isSafeElicitationUri("file:///etc/passwd"))
        assertFalse(isSafeElicitationUri("  "))
        assertFalse(isSafeElicitationUri(null))
    }

    @Test
    fun serializesTypedElicitationFormContentJson() {
        val fields = listOf(
            ElicitationFieldInfo(
                name = "strategy",
                title = "Strategy",
                description = null,
                fieldType = "enum",
                required = true,
                options = listOf(ElicitationOptionInfo("balanced", "Balanced", null)),
                defaultValue = "balanced",
            ),
            ElicitationFieldInfo(
                name = "dry_run",
                title = "Dry Run",
                description = null,
                fieldType = "boolean",
                required = false,
                options = emptyList(),
                defaultValue = "true",
            ),
            ElicitationFieldInfo(
                name = "retries",
                title = "Retries",
                description = null,
                fieldType = "integer",
                required = false,
                options = emptyList(),
                defaultValue = null,
            ),
            ElicitationFieldInfo(
                name = "targets",
                title = "Targets",
                description = null,
                fieldType = "multi_enum",
                required = false,
                options = listOf(
                    ElicitationOptionInfo("web", "Web", null),
                    ElicitationOptionInfo("android", "Android", null),
                ),
                defaultValue = null,
            ),
        )
        val raw = buildElicitationContentJson(
            fields = fields,
            textValues = mapOf("strategy" to "balanced", "retries" to "3"),
            boolValues = mapOf("dry_run" to true),
            multiValues = mapOf("targets" to linkedSetOf("web", "android")),
        )
        val obj = JSONObject(raw)
        assertEquals("balanced", obj.getString("strategy"))
        assertTrue(obj.getBoolean("dry_run"))
        assertEquals(3L, obj.getLong("retries"))
        assertEquals(2, obj.getJSONArray("targets").length())
    }
}
