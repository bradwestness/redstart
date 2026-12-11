package cc.westness.redstart

import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.DocumentScanner
import androidx.compose.material.icons.filled.Image
import androidx.compose.material.icons.filled.MyLocation
import androidx.compose.material.icons.filled.PhotoCamera
import androidx.compose.material.icons.filled.TextFields
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Slider
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AttachActionBottomSheet(
    canAttachImages: Boolean,
    onTakePhoto: () -> Unit,
    onScanDocument: () -> Unit,
    onScanTextOcr: () -> Unit,
    onPickPhoto: () -> Unit,
    onAttachLocation: () -> Unit,
    onDismiss: () -> Unit,
) {
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(bottom = 24.dp),
        ) {
            Text(
                text = "Attach & Capture",
                style = MaterialTheme.typography.titleMedium,
                modifier = Modifier.padding(horizontal = 20.dp, vertical = 8.dp),
            )
            HorizontalDivider()

            if (canAttachImages) {
                AttachSheetRow(
                    icon = Icons.Default.PhotoCamera,
                    title = "Take Photo",
                    subtitle = "Snap a whiteboard, monitor error, or hardware rack",
                    onClick = { onDismiss(); onTakePhoto() },
                )
                AttachSheetRow(
                    icon = Icons.Default.DocumentScanner,
                    title = "Scan Document",
                    subtitle = "Auto-crop, deskew, and multi-page ML Kit scanner",
                    onClick = { onDismiss(); onScanDocument() },
                )
            }
            AttachSheetRow(
                icon = Icons.Default.TextFields,
                title = "Scan Text (OCR)",
                subtitle = "Extract serial numbers, labels, or stack traces into prompt",
                onClick = { onDismiss(); onScanTextOcr() },
            )
            if (canAttachImages) {
                AttachSheetRow(
                    icon = Icons.Default.Image,
                    title = "Photo Library",
                    subtitle = "Attach an existing screenshot or image",
                    onClick = { onDismiss(); onPickPhoto() },
                )
            }
            AttachSheetRow(
                icon = Icons.Default.MyLocation,
                title = "Attach Location",
                subtitle = "One-tap opt-in city & GPS context (never tracked)",
                onClick = { onDismiss(); onAttachLocation() },
            )
        }
    }
}

@Composable
private fun AttachSheetRow(
    icon: ImageVector,
    title: String,
    subtitle: String,
    onClick: () -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clickable(onClick = onClick)
            .padding(horizontal = 20.dp, vertical = 12.dp),
        horizontalArrangement = Arrangement.spacedBy(14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(imageVector = icon, contentDescription = null, tint = MaterialTheme.colorScheme.primary)
        Column(modifier = Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.bodyLarge)
            Text(
                text = subtitle,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        Icon(
            imageVector = Icons.AutoMirrored.Filled.KeyboardArrowRight,
            contentDescription = null,
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun VoiceSettingsBottomSheet(
    voices: List<TtsVoiceOption>,
    selectedVoiceName: String?,
    speechRate: Float,
    speechPitch: Float,
    onSelectVoice: (String?) -> Unit,
    onSpeechRateChange: (Float) -> Unit,
    onSpeechPitchChange: (Float) -> Unit,
    onPreview: () -> Unit,
    onDismiss: () -> Unit,
) {
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(modifier = Modifier.fillMaxWidth().padding(bottom = 24.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 4.dp),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(text = "Voice & Speech", style = MaterialTheme.typography.titleMedium)
                TextButton(onClick = onPreview) { Text("Preview") }
            }
            HorizontalDivider()

            Column(
                modifier = Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 12.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                    Text("Speed", style = MaterialTheme.typography.labelLarge)
                    Text(
                        text = String.format("%.2fx", speechRate),
                        style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace),
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                @Suppress("DEPRECATION")
                Slider(
                    value = speechRate,
                    onValueChange = onSpeechRateChange,
                    onValueChangeFinished = onPreview,
                    valueRange = 0.75f..1.75f,
                )

                Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                    Text("Pitch", style = MaterialTheme.typography.labelLarge)
                    Text(
                        text = String.format("%.2fx", speechPitch),
                        style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace),
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                @Suppress("DEPRECATION")
                Slider(
                    value = speechPitch,
                    onValueChange = onSpeechPitchChange,
                    onValueChangeFinished = onPreview,
                    valueRange = 0.80f..1.25f,
                )
            }

            HorizontalDivider()
            Text(
                text = "Voice (${voices.size} available)",
                style = MaterialTheme.typography.labelLarge,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(horizontal = 20.dp, vertical = 10.dp),
            )

            LazyColumn(modifier = Modifier.fillMaxWidth().heightIn(max = 300.dp)) {
                item(key = "system_default") {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable { onSelectVoice(null) }
                            .padding(horizontal = 16.dp, vertical = 10.dp),
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        RadioButton(selected = selectedVoiceName.isNullOrBlank(), onClick = null)
                        Column(modifier = Modifier.weight(1f)) {
                            Text("System default", style = MaterialTheme.typography.bodyMedium)
                            Text(
                                "Uses your Android device's preferred TTS voice",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    }
                }
                items(voices, key = { it.name }) { voice ->
                    val selected = voice.name == selectedVoiceName
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable { onSelectVoice(voice.name) }
                            .padding(horizontal = 16.dp, vertical = 10.dp),
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        RadioButton(selected = selected, onClick = null)
                        Column(modifier = Modifier.weight(1f)) {
                            Text(
                                text = voice.displayName,
                                style = MaterialTheme.typography.bodyMedium,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            Text(
                                text = voice.detail,
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AboutBottomSheet(
    versionName: String,
    birdDrawableRes: Int,
    onDismiss: () -> Unit,
    serverSection: (@Composable () -> Unit)? = null,
) {
    val context = LocalContext.current
    var showLicenses by remember { mutableStateOf(false) }
    val openUrl: (String) -> Unit = { url -> runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url))) } }
    if (showLicenses) {
        val catalog = remember(context) { OssLicensesLoader.load(context) }
        OssLicensesBottomSheet(catalog = catalog, onOpenUrl = openUrl, onDismiss = { showLicenses = false })
    } else {
        ModalBottomSheet(onDismissRequest = onDismiss) {
            AboutSheetContent(versionName, birdDrawableRes, openUrl, { showLicenses = true }, serverSection)
        }
    }
}

@Composable
internal fun AboutSheetContent(
    versionName: String,
    birdDrawableRes: Int,
    onOpenUrl: (String) -> Unit,
    onOpenLicenses: () -> Unit = {},
    serverSection: (@Composable () -> Unit)? = null,
) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 24.dp)
            .padding(bottom = 28.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Image(
            painter = painterResource(birdDrawableRes),
            contentDescription = "Redstart logo",
            modifier = Modifier.size(64.dp),
        )
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(text = "Redstart", style = MaterialTheme.typography.headlineSmall)
            if (BuildConfig.DEBUG) {
                Surface(
                    shape = RoundedCornerShape(999.dp),
                    color = MaterialTheme.colorScheme.tertiaryContainer,
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.tertiary.copy(alpha = 0.5f)),
                ) {
                    Text(
                        text = "DEV",
                        style = MaterialTheme.typography.labelSmall.copy(
                            fontFamily = FontFamily.Monospace,
                            fontWeight = FontWeight.Bold,
                        ),
                        color = MaterialTheme.colorScheme.onTertiaryContainer,
                        modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
                    )
                }
            }
        }
        Text(
            text = "Version $versionName",
            style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Text(
            text = "Tailscale-native voice & mobile client for Agent Client Protocol (ACP) coding agents.",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        serverSection?.invoke()
        Surface(
            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.6f),
            shape = MaterialTheme.shapes.small,
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Column(
                modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
                verticalArrangement = Arrangement.spacedBy(3.dp),
            ) {
                Text(
                    text = "Why Redstart?",
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.primary,
                )
                Text(
                    text = "Named after the redstart—a songbird known for its bright flame-orange tail. The name comes from Old English rēadsteort (steort = \"tail\"), a nod to staying privately connected over your Tailscale tailnet.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
        HorizontalDivider(modifier = Modifier.padding(vertical = 4.dp))

        val links = listOf(
            "Project Website" to "https://redstart.westness.cc",
            "Documentation & Wiki" to "https://github.com/bradwestness/redstart/wiki",
            "GitHub Repository" to "https://github.com/bradwestness/redstart",
        )
        links.forEach { (label, url) ->
            Surface(
                color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.6f),
                shape = MaterialTheme.shapes.small,
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                modifier = Modifier.fillMaxWidth().clickable { onOpenUrl(url) },
            ) {
                Column(modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp)) {
                    Text(text = label, style = MaterialTheme.typography.bodyMedium)
                    Text(
                        text = url.removePrefix("https://"),
                        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                        color = MaterialTheme.colorScheme.primary,
                    )
                }
            }
        }

        Surface(
            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.6f),
            shape = MaterialTheme.shapes.small,
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
            modifier = Modifier.fillMaxWidth().clickable(onClick = onOpenLicenses),
        ) {
            Column(modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp)) {
                Text(text = "Open Source Licenses", style = MaterialTheme.typography.bodyMedium)
                Text(
                    text = "Rust crates & Android libraries (generated at build time)",
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }

        Text(
            text = "MIT Licensed · Built with Rust, UniFFI & Jetpack Compose",
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(top = 6.dp),
        )
    }
}
