package cc.westness.redstart

import android.content.Context
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import org.json.JSONObject

data class OssNotice(
    val name: String,
    val version: String,
    val license: String,
    val url: String,
)

data class OssCatalog(
    val rust: List<OssNotice> = emptyList(),
    val android: List<OssNotice> = emptyList(),
)

object OssLicensesLoader {
    fun load(context: Context): OssCatalog {
        val raw = runCatching {
            context.assets.open("oss_licenses.json").bufferedReader().use { it.readText() }
        }.getOrNull() ?: return OssCatalog()
        return parse(raw)
    }

    internal fun parse(json: String): OssCatalog {
        return runCatching {
            val root = JSONObject(json)
            OssCatalog(
                rust = parseArray(root, "rust"),
                android = parseArray(root, "android"),
            )
        }.getOrDefault(OssCatalog())
    }

    private fun parseArray(root: JSONObject, key: String): List<OssNotice> {
        val arr = root.optJSONArray(key) ?: return emptyList()
        return buildList {
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                val name = obj.optString("name")
                if (name.isBlank()) continue
                add(
                    OssNotice(
                        name = name,
                        version = obj.optString("version", ""),
                        license = obj.optString("license", ""),
                        url = obj.optString("url", ""),
                    ),
                )
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun OssLicensesBottomSheet(
    catalog: OssCatalog,
    onOpenUrl: (String) -> Unit,
    onDismiss: () -> Unit,
) {
    ModalBottomSheet(onDismissRequest = onDismiss) {
        OssLicensesContent(
            catalog = catalog,
            onOpenUrl = onOpenUrl,
        )
    }
}

@Composable
internal fun OssLicensesContent(
    catalog: OssCatalog,
    onOpenUrl: (String) -> Unit,
) {
    var showRust by remember { mutableStateOf(true) }
    val activeList = if (showRust) catalog.rust else catalog.android

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(bottom = 24.dp),
    ) {
        Text(
            text = "Open Source Software",
            style = MaterialTheme.typography.titleMedium,
            modifier = Modifier.padding(horizontal = 20.dp, vertical = 8.dp),
        )
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 20.dp, vertical = 4.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            FilterChip(
                selected = showRust,
                onClick = { showRust = true },
                label = { Text("Rust (${catalog.rust.size})") },
            )
            FilterChip(
                selected = !showRust,
                onClick = { showRust = false },
                label = { Text("Android (${catalog.android.size})") },
            )
        }
        HorizontalDivider(modifier = Modifier.padding(top = 6.dp))

        LazyColumn(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(max = 380.dp),
        ) {
            items(activeList, key = { "${it.name}@${it.version}" }) { item ->
                val clickableMod = if (item.url.isNotBlank()) {
                    Modifier.clickable { onOpenUrl(item.url) }
                } else {
                    Modifier
                }
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .then(clickableMod)
                        .padding(horizontal = 20.dp, vertical = 10.dp),
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            text = item.name,
                            style = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                        if (item.version.isNotBlank()) {
                            Text(
                                text = item.version,
                                style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.padding(start = 8.dp),
                            )
                        }
                    }
                    if (item.license.isNotBlank()) {
                        Text(
                            text = item.license,
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.primary,
                        )
                    }
                }
                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.4f))
            }
        }
    }
}
