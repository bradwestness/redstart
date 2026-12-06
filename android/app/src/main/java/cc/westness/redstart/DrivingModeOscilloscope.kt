package cc.westness.redstart

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.unit.dp
import cc.westness.redstart.ui.theme.agentBrandColorsFor
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.exp
import kotlin.math.pow
import kotlin.math.sin

private const val MAX_RMS_DB = 12f
private const val ATTACK_RATE = 14f
private const val RELEASE_RATE = 5.5f
private const val MAX_FRAME_DT_SEC = 0.05f
private const val WAVE_SEGMENTS = 140
private const val COLOR_TRANSITION_MS = 320
private const val TWO_PI = (2.0 * PI).toFloat()

internal object DrivingOscilloscopeMath {
    fun normalizeRmsDb(rmsDb: Float): Float {
        if (!rmsDb.isFinite() || rmsDb <= 0f) return 0f
        val linear = (rmsDb / MAX_RMS_DB).coerceIn(0f, 1f)
        return linear.pow(0.75f).coerceIn(0f, 1f)
    }

    fun smoothAmplitude(current: Float, target: Float, dtSeconds: Float): Float {
        val safeCur = if (current.isFinite()) current.coerceIn(0f, 1f) else 0f
        val safeTarget = if (target.isFinite()) target.coerceIn(0f, 1f) else 0f
        if (!dtSeconds.isFinite() || dtSeconds <= 0f) return safeCur
        val dt = dtSeconds.coerceAtMost(MAX_FRAME_DT_SEC)
        val rate = if (safeTarget > safeCur) ATTACK_RATE else RELEASE_RATE
        val factor = 1f - exp(-rate * dt)
        return (safeCur + (safeTarget - safeCur) * factor).coerceIn(0f, 1f)
    }

    fun targetEnvelope(phase: DrivingPhase, normalizedRms: Float, timeSec: Float): Float {
        val t = if (timeSec.isFinite()) timeSec else 0f
        val rms = if (normalizedRms.isFinite()) normalizedRms.coerceIn(0f, 1f) else 0f
        val raw = when (phase) {
            DrivingPhase.LISTENING -> 0.20f + 0.80f * rms
            DrivingPhase.SPEAKING -> {
                val cadence = abs(sin(t * 4.8f)) * 0.28f + abs(sin(t * 10.9f + 0.7f)) * 0.20f
                val swell = 0.08f * sin(t * 1.9f)
                0.34f + cadence + swell
            }
            DrivingPhase.THINKING -> 0.24f + 0.16f * (0.5f + 0.5f * sin(t * 2.6f))
            DrivingPhase.NEEDS_INPUT -> {
                val pulse = sin(t * 3.2f).coerceAtLeast(0f).pow(4)
                0.20f + 0.34f * pulse
            }
            DrivingPhase.READY -> 0.10f + 0.035f * sin(t * 1.3f)
            DrivingPhase.PAUSED -> 0.045f
            DrivingPhase.DISCONNECTED -> 0.03f + 0.02f * sin(t * 1.6f).coerceAtLeast(0f)
        }
        return if (raw.isFinite()) raw.coerceIn(0f, 1f) else 0f
    }

    fun sampleWaveY(
        xNorm: Float,
        phase: DrivingPhase,
        amplitude: Float,
        timeSec: Float,
        harmonicIndex: Int = 0,
    ): Float {
        if (!xNorm.isFinite() || !amplitude.isFinite() || !timeSec.isFinite()) return 0f
        val x = xNorm.coerceIn(0f, 1f)
        val amp = amplitude.coerceIn(0f, 1f)
        // Hann-like edge taper so traces pin cleanly to the oscilloscope horizon edges.
        val window = sin(PI.toFloat() * x).coerceAtLeast(0f).pow(1.35f)
        val shift = harmonicIndex * 1.15f
        val speedScale = when (phase) {
            DrivingPhase.LISTENING -> 1.25f
            DrivingPhase.SPEAKING -> 1.45f
            DrivingPhase.THINKING -> 0.85f
            DrivingPhase.NEEDS_INPUT -> 1.05f
            DrivingPhase.READY -> 0.45f
            DrivingPhase.PAUSED -> 0.25f
            DrivingPhase.DISCONNECTED -> 0.35f
        }
        val t = timeSec * speedScale
        val primary = sin(TWO_PI * (2.2f + harmonicIndex * 0.65f) * x - t * 4.4f + shift)
        val secondary = sin(TWO_PI * (4.6f + harmonicIndex * 0.9f) * x + t * 2.9f - shift * 0.7f)
        val tertiary = sin(TWO_PI * (7.8f + harmonicIndex * 1.1f) * x - t * 6.1f + shift * 1.3f)
        val mix = when (phase) {
            DrivingPhase.LISTENING -> 0.56f * primary + 0.28f * secondary + 0.16f * tertiary
            DrivingPhase.SPEAKING -> 0.48f * primary + 0.34f * secondary + 0.18f * tertiary
            DrivingPhase.THINKING -> {
                // Traveling Gaussian wave packet sweeping smoothly across the scope.
                val packetCenter = 0.5f + 0.34f * sin(timeSec * 1.9f + harmonicIndex * 0.7f)
                val dist = x - packetCenter
                val packet = exp(-(dist * dist) / 0.028f)
                (0.32f + 0.68f * packet) * (0.72f * primary + 0.28f * secondary)
            }
            DrivingPhase.NEEDS_INPUT -> 0.66f * primary + 0.34f * tertiary
            DrivingPhase.READY,
            DrivingPhase.PAUSED,
            DrivingPhase.DISCONNECTED,
            -> 0.85f * primary + 0.15f * secondary
        }
        val scale = when (harmonicIndex) {
            0 -> 1.0f
            1 -> 0.64f
            else -> 0.38f
        }
        val result = mix * window * amp * scale
        return if (result.isFinite()) result.coerceIn(-1f, 1f) else 0f
    }
}

internal data class DrivingPhasePalette(
    val primary: Color,
    val secondary: Color,
    val ambient: Color,
)

internal data class DrivingSurfaceColors(
    val background: Color,
    val surface: Color,
)

internal fun drivingSurfaceColorsFor(agentId: String?): DrivingSurfaceColors {
    val brand = agentBrandColorsFor(agentId)
    return DrivingSurfaceColors(
        background = lerp(Color(0xFF05070D), brand.container, 0.16f),
        surface = lerp(Color(0xFF111622), brand.container, 0.26f),
    )
}

internal fun paletteForDrivingPhase(
    phase: DrivingPhase,
    agentId: String? = null,
): DrivingPhasePalette {
    val brand = agentBrandColorsFor(agentId)
    return when (phase) {
        DrivingPhase.LISTENING -> DrivingPhasePalette(
            primary = brand.primary,
            secondary = brand.secondary,
            ambient = brand.container,
        )
        DrivingPhase.SPEAKING -> DrivingPhasePalette(
            primary = brand.secondary,
            secondary = brand.primary,
            ambient = lerp(brand.container, brand.primary, 0.22f),
        )
        DrivingPhase.THINKING -> DrivingPhasePalette(
            primary = lerp(brand.primary, Color(0xFFFFD166), 0.34f),
            secondary = brand.secondary,
            ambient = lerp(brand.container, Color(0xFF3A240B), 0.30f),
        )
        DrivingPhase.NEEDS_INPUT -> DrivingPhasePalette(
            primary = Color(0xFFFF9F43),
            secondary = brand.primary,
            ambient = Color(0xFF3F200C),
        )
        DrivingPhase.READY -> DrivingPhasePalette(
            primary = lerp(brand.primary, Color(0xFF64748B), 0.52f),
            secondary = lerp(brand.secondary, Color(0xFF475569), 0.58f),
            ambient = lerp(brand.container, Color(0xFF0B101B), 0.55f),
        )
        DrivingPhase.PAUSED -> DrivingPhasePalette(
            primary = lerp(brand.primary, Color(0xFF7A8CA3), 0.68f),
            secondary = Color(0xFF53657D),
            ambient = lerp(brand.container, Color(0xFF0A0F1A), 0.72f),
        )
        DrivingPhase.DISCONNECTED -> DrivingPhasePalette(
            primary = Color(0xFFE05263),
            secondary = Color(0xFF9C3444),
            ambient = Color(0xFF301118),
        )
    }
}

@Composable
internal fun DrivingModeOscilloscope(
    phase: DrivingPhase,
    voiceRmsDb: Float,
    modifier: Modifier = Modifier,
    agentId: String? = null,
) {
    val latestPhase by rememberUpdatedState(phase)
    val latestRms by rememberUpdatedState(voiceRmsDb)
    var timeSec by remember { mutableFloatStateOf(0f) }
    var displayAmplitude by remember { mutableFloatStateOf(0.12f) }

    val targetPalette = paletteForDrivingPhase(phase, agentId)
    val primaryColor by animateColorAsState(
        targetValue = targetPalette.primary,
        animationSpec = tween(durationMillis = COLOR_TRANSITION_MS),
        label = "driving_scope_primary",
    )
    val secondaryColor by animateColorAsState(
        targetValue = targetPalette.secondary,
        animationSpec = tween(durationMillis = COLOR_TRANSITION_MS),
        label = "driving_scope_secondary",
    )
    val ambientColor by animateColorAsState(
        targetValue = targetPalette.ambient,
        animationSpec = tween(durationMillis = COLOR_TRANSITION_MS),
        label = "driving_scope_ambient",
    )

    LaunchedEffect(Unit) {
        var lastNanos = 0L
        while (true) {
            withFrameNanos { frameNanos ->
                val dt = if (lastNanos == 0L) {
                    1f / 60f
                } else {
                    ((frameNanos - lastNanos) / 1_000_000_000f).coerceIn(0f, MAX_FRAME_DT_SEC)
                }
                lastNanos = frameNanos
                timeSec = (timeSec + dt) % 3600f
                val normRms = DrivingOscilloscopeMath.normalizeRmsDb(latestRms)
                val targetAmp = DrivingOscilloscopeMath.targetEnvelope(latestPhase, normRms, timeSec)
                displayAmplitude = DrivingOscilloscopeMath.smoothAmplitude(displayAmplitude, targetAmp, dt)
            }
        }
    }

    val tracePaths = remember { Array(3) { Path() } }

    Canvas(modifier = modifier.fillMaxSize()) {
        val w = size.width
        val h = size.height
        if (w <= 0f || h <= 0f) return@Canvas
        val centerY = h * 0.5f
        val maxDeflection = (h * 0.34f).coerceAtMost(w * 0.36f)

        drawScopeAmbientGlow(
            center = Offset(w * 0.5f, centerY),
            radius = maxOf(w, h) * 0.58f,
            ambientColor = ambientColor,
            amplitude = displayAmplitude,
        )
        drawScopeGraticule(w = w, h = h, centerY = centerY, accent = primaryColor)

        val frame = OscilloscopeFrame(w, centerY, maxDeflection, phase, displayAmplitude, timeSec)
        drawPhaseOverlayAnimation(
            frame = frame,
            height = h,
            primaryColor = primaryColor,
            secondaryColor = secondaryColor,
        )

        buildOscilloscopePath(tracePaths[2], frame, 2)
        buildOscilloscopePath(tracePaths[1], frame, 1)
        buildOscilloscopePath(tracePaths[0], frame, 0)

        val traceDash = if (phase == DrivingPhase.DISCONNECTED) {
            PathEffect.dashPathEffect(floatArrayOf(14.dp.toPx(), 10.dp.toPx()), timeSec * 24f)
        } else {
            null
        }
        drawPath(
            path = tracePaths[2],
            color = secondaryColor.copy(alpha = 0.20f),
            style = Stroke(width = 1.6.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round, pathEffect = traceDash),
        )
        drawPath(
            path = tracePaths[1],
            color = secondaryColor.copy(alpha = 0.42f),
            style = Stroke(width = 2.2.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round, pathEffect = traceDash),
        )
        drawPhosphorPrimaryTrace(tracePaths[0], primaryColor, traceDash)
    }
}

private fun DrawScope.drawScopeAmbientGlow(
    center: Offset,
    radius: Float,
    ambientColor: Color,
    amplitude: Float,
) {
    val glowAlpha = (0.45f + 0.35f * amplitude).coerceIn(0f, 0.85f)
    drawCircle(
        brush = Brush.radialGradient(
            colors = listOf(ambientColor.copy(alpha = glowAlpha), Color.Transparent),
            center = center,
            radius = radius.coerceAtLeast(1f),
        ),
        radius = radius.coerceAtLeast(1f),
        center = center,
    )
}

private fun DrawScope.drawScopeGraticule(
    w: Float,
    h: Float,
    centerY: Float,
    accent: Color,
) {
    val lineColor = accent.copy(alpha = 0.08f)
    val tickColor = accent.copy(alpha = 0.14f)
    val strokeW = 1.dp.toPx()
    drawLine(lineColor, Offset(0f, centerY), Offset(w, centerY), strokeWidth = strokeW)
    drawLine(lineColor, Offset(w * 0.5f, h * 0.18f), Offset(w * 0.5f, h * 0.82f), strokeWidth = strokeW)
    val tickHalf = 4.dp.toPx()
    for (i in 1..7) {
        val x = w * (i / 8f)
        drawLine(tickColor, Offset(x, centerY - tickHalf), Offset(x, centerY + tickHalf), strokeWidth = strokeW)
    }
}

private data class OscilloscopeFrame(
    val width: Float,
    val centerY: Float,
    val maxDeflection: Float,
    val phase: DrivingPhase,
    val amplitude: Float,
    val timeSec: Float,
)

private fun buildOscilloscopePath(
    path: Path,
    frame: OscilloscopeFrame,
    harmonicIndex: Int,
) {
    path.reset()
    for (i in 0..WAVE_SEGMENTS) {
        val xNorm = i.toFloat() / WAVE_SEGMENTS.toFloat()
        val x = xNorm * frame.width
        val sample = DrivingOscilloscopeMath.sampleWaveY(
            xNorm = xNorm,
            phase = frame.phase,
            amplitude = frame.amplitude,
            timeSec = frame.timeSec,
            harmonicIndex = harmonicIndex,
        )
        val y = frame.centerY - sample * frame.maxDeflection
        if (i == 0) path.moveTo(x, y) else path.lineTo(x, y)
    }
}

private fun DrawScope.drawPhaseOverlayAnimation(
    frame: OscilloscopeFrame,
    height: Float,
    primaryColor: Color,
    secondaryColor: Color,
) {
    val center = Offset(frame.width * 0.5f, frame.centerY)
    val baseR = minOf(frame.width, height) * 0.19f
    val timeSec = frame.timeSec
    when (frame.phase) {
        DrivingPhase.NEEDS_INPUT -> {
            // Staggered double-beat radar pulse rings signal hands-free input attention.
            for (ring in 0..1) {
                val p = ((timeSec * 0.85f + ring * 0.5f) % 1f)
                val alpha = ((1f - p) * 0.34f).coerceIn(0f, 0.34f)
                drawCircle(
                    color = primaryColor.copy(alpha = alpha),
                    radius = baseR * 0.85f + p * 54.dp.toPx(),
                    center = center,
                    style = Stroke(width = 2.2.dp.toPx()),
                )
            }
        }
        DrivingPhase.THINKING -> {
            // Rotating 3-node orbital ring visually distinguishes thinking from listening/speaking.
            val orbitR = baseR * 0.92f
            drawCircle(
                color = primaryColor.copy(alpha = 0.14f),
                radius = orbitR,
                center = center,
                style = Stroke(width = 1.4.dp.toPx()),
            )
            for (i in 0..2) {
                val angle = timeSec * 2.4f + i * (TWO_PI / 3f)
                val dot = Offset(center.x + cos(angle) * orbitR, center.y + sin(angle) * orbitR)
                drawCircle(
                    color = if (i == 0) primaryColor.copy(alpha = 0.85f) else secondaryColor.copy(alpha = 0.55f),
                    radius = if (i == 0) 4.5.dp.toPx() else 3.2.dp.toPx(),
                    center = dot,
                )
            }
        }
        DrivingPhase.SPEAKING -> {
            // Subtle breathing outer ring indicates acoustic barge-in is armed while speaking.
            val breathe = 0.5f + 0.5f * sin(timeSec * 3.1f)
            drawCircle(
                color = secondaryColor.copy(alpha = 0.12f + 0.12f * breathe),
                radius = baseR * (1.05f + 0.12f * frame.amplitude),
                center = center,
                style = Stroke(width = 1.8.dp.toPx()),
            )
        }
        DrivingPhase.LISTENING -> {
            // Responsive live voice ring expanding with microphone RMS energy.
            val ringR = baseR * (0.72f + 0.45f * frame.amplitude)
            drawCircle(
                color = primaryColor.copy(alpha = (0.14f + 0.24f * frame.amplitude).coerceIn(0f, 0.38f)),
                radius = ringR,
                center = center,
                style = Stroke(width = 1.8.dp.toPx()),
            )
        }
        DrivingPhase.PAUSED -> {
            val breathe = 0.5f + 0.5f * sin(timeSec * 1.1f)
            drawCircle(
                color = primaryColor.copy(alpha = 0.08f + 0.06f * breathe),
                radius = baseR * 0.75f,
                center = center,
                style = Stroke(width = 1.4.dp.toPx()),
            )
        }
        DrivingPhase.READY,
        DrivingPhase.DISCONNECTED,
        -> Unit
    }
}

private fun DrawScope.drawPhosphorPrimaryTrace(
    path: Path,
    primaryColor: Color,
    pathEffect: PathEffect? = null,
) {
    drawPath(
        path = path,
        color = primaryColor.copy(alpha = 0.14f),
        style = Stroke(width = 16.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round, pathEffect = pathEffect),
    )
    drawPath(
        path = path,
        color = primaryColor.copy(alpha = 0.34f),
        style = Stroke(width = 6.5.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round, pathEffect = pathEffect),
    )
    drawPath(
        path = path,
        color = primaryColor.copy(alpha = 0.96f),
        style = Stroke(width = 2.6.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round, pathEffect = pathEffect),
    )
}
