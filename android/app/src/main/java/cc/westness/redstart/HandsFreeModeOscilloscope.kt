package cc.westness.redstart

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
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
import kotlin.math.exp
import kotlin.math.pow
import kotlin.math.sin

private const val MAX_RMS_DB = 12f
private const val SILENCE_RMS_GATE = 0.08f
private const val ATTACK_RATE = 10f
private const val RELEASE_RATE = 3.8f
private const val MAX_FRAME_DT_SEC = 0.05f
private const val WAVE_SEGMENTS = 100
private const val COLOR_TRANSITION_MS = 450
private const val TWO_PI = (2.0 * PI).toFloat()
private const val STILL_AMPLITUDE_EPSILON = 0.0015f

internal object HandsFreeOscilloscopeMath {
    fun normalizeRmsDb(rmsDb: Float): Float {
        if (!rmsDb.isFinite() || rmsDb <= 0f) return 0f
        val linear = (rmsDb / MAX_RMS_DB).coerceIn(0f, 1f)
        return linear.pow(0.85f).coerceIn(0f, 1f)
    }

    fun smoothAmplitude(current: Float, target: Float, dtSeconds: Float): Float {
        val safeCur = if (current.isFinite()) current.coerceIn(0f, 1f) else 0f
        val safeTarget = if (target.isFinite()) target.coerceIn(0f, 1f) else 0f
        if (!dtSeconds.isFinite() || dtSeconds <= 0f) return safeCur
        val dt = dtSeconds.coerceAtMost(MAX_FRAME_DT_SEC)
        val rate = if (safeTarget > safeCur) ATTACK_RATE else RELEASE_RATE
        val factor = 1f - exp(-rate * dt)
        val next = (safeCur + (safeTarget - safeCur) * factor).coerceIn(0f, 1f)
        return if (safeTarget == 0f && next < STILL_AMPLITUDE_EPSILON) 0f else next
    }

    /**
     * Returns the wave deflection amplitude in `0..1`.
     * Stillness-first: stays dead-flat (`0f`) whenever nothing is actively speaking or being heard,
     * so quiet periods emit zero peripheral motion distraction while hands-free.
     */
    fun targetEnvelope(phase: HandsFreePhase, normalizedRms: Float, timeSec: Float): Float {
        val t = if (timeSec.isFinite()) timeSec else 0f
        val rms = if (normalizedRms.isFinite()) normalizedRms.coerceIn(0f, 1f) else 0f
        val raw = when (phase) {
            HandsFreePhase.LISTENING -> {
                if (rms <= SILENCE_RMS_GATE) {
                    0f
                } else {
                    ((rms - SILENCE_RMS_GATE) / (1f - SILENCE_RMS_GATE)).coerceIn(0f, 1f) * 0.85f
                }
            }
            HandsFreePhase.SPEAKING -> {
                val cadence = abs(sin(t * 2.4f)) * 0.18f + abs(sin(t * 5.1f + 0.6f)) * 0.09f
                val swell = 0.04f * sin(t * 1.1f)
                0.16f + cadence + swell
            }
            HandsFreePhase.THINKING,
            HandsFreePhase.NEEDS_INPUT,
            HandsFreePhase.READY,
            HandsFreePhase.PAUSED,
            HandsFreePhase.DISCONNECTED,
            -> 0f
        }
        return if (raw.isFinite()) raw.coerceIn(0f, 1f) else 0f
    }

    fun sampleWaveY(
        xNorm: Float,
        phase: HandsFreePhase,
        amplitude: Float,
        timeSec: Float,
        harmonicIndex: Int = 0,
    ): Float {
        if (!xNorm.isFinite() || !amplitude.isFinite() || !timeSec.isFinite()) return 0f
        val amp = amplitude.coerceIn(0f, 1f)
        if (amp <= 0f) return 0f
        val x = xNorm.coerceIn(0f, 1f)
        val window = sin(PI.toFloat() * x).coerceAtLeast(0f).pow(1.75f)
        val shift = harmonicIndex * 1.35f
        val speedScale = when (phase) {
            HandsFreePhase.LISTENING -> 0.72f
            HandsFreePhase.SPEAKING -> 0.78f
            else -> 0.35f
        }
        val t = timeSec * speedScale
        val primary = sin(TWO_PI * (1.25f + harmonicIndex * 0.35f) * x - t * 2.5f + shift)
        val secondary = sin(TWO_PI * (2.35f + harmonicIndex * 0.45f) * x + t * 1.7f - shift * 0.5f)
        val mix = 0.74f * primary + 0.26f * secondary
        val scale = if (harmonicIndex == 0) 1.0f else 0.48f
        val result = mix * window * amp * scale
        return if (result.isFinite()) result.coerceIn(-1f, 1f) else 0f
    }
}

internal data class HandsFreePhasePalette(
    val primary: Color,
    val secondary: Color,
    val ambient: Color,
)

internal data class HandsFreeSurfaceColors(
    val background: Color,
    val surface: Color,
)

internal fun handsFreeSurfaceColorsFor(agentId: String?): HandsFreeSurfaceColors {
    val brand = agentBrandColorsFor(agentId)
    return HandsFreeSurfaceColors(
        background = lerp(Color(0xFF040508), brand.container, 0.08f),
        surface = lerp(Color(0xFF0C0F16), brand.container, 0.14f),
    )
}

internal fun paletteForHandsFreePhase(
    phase: HandsFreePhase,
    agentId: String? = null,
): HandsFreePhasePalette {
    val brand = agentBrandColorsFor(agentId)
    return when (phase) {
        HandsFreePhase.LISTENING -> HandsFreePhasePalette(
            primary = brand.primary,
            secondary = brand.secondary,
            ambient = brand.container,
        )
        HandsFreePhase.SPEAKING -> HandsFreePhasePalette(
            primary = brand.secondary,
            secondary = brand.primary,
            ambient = lerp(brand.container, brand.primary, 0.16f),
        )
        HandsFreePhase.THINKING -> HandsFreePhasePalette(
            primary = lerp(brand.primary, Color(0xFFFFD166), 0.28f),
            secondary = brand.secondary,
            ambient = lerp(brand.container, Color(0xFF2B1C09), 0.24f),
        )
        HandsFreePhase.NEEDS_INPUT -> HandsFreePhasePalette(
            primary = Color(0xFFFFA952),
            secondary = brand.primary,
            ambient = Color(0xFF2E180A),
        )
        HandsFreePhase.READY -> HandsFreePhasePalette(
            primary = lerp(brand.primary, Color(0xFF64748B), 0.56f),
            secondary = lerp(brand.secondary, Color(0xFF475569), 0.62f),
            ambient = lerp(brand.container, Color(0xFF090C14), 0.65f),
        )
        HandsFreePhase.PAUSED -> HandsFreePhasePalette(
            primary = lerp(brand.primary, Color(0xFF7A8CA3), 0.70f),
            secondary = Color(0xFF53657D),
            ambient = lerp(brand.container, Color(0xFF080B12), 0.78f),
        )
        HandsFreePhase.DISCONNECTED -> HandsFreePhasePalette(
            primary = Color(0xFFE05263),
            secondary = Color(0xFF9C3444),
            ambient = Color(0xFF260E14),
        )
    }
}

private fun phaseNeedsContinuousAnimation(phase: HandsFreePhase, normalizedRms: Float): Boolean =
    when (phase) {
        HandsFreePhase.SPEAKING,
        HandsFreePhase.THINKING,
        HandsFreePhase.NEEDS_INPUT,
        -> true
        HandsFreePhase.LISTENING -> normalizedRms > SILENCE_RMS_GATE
        HandsFreePhase.READY,
        HandsFreePhase.PAUSED,
        HandsFreePhase.DISCONNECTED,
        -> false
    }

@Composable
internal fun HandsFreeModeOscilloscope(
    phase: HandsFreePhase,
    voiceRmsDb: Float,
    modifier: Modifier = Modifier,
    agentId: String? = null,
    onFrameSample: ((amplitude: Float, timeSec: Float) -> Unit)? = null,
) {
    val latestPhase by rememberUpdatedState(phase)
    val latestRms by rememberUpdatedState(voiceRmsDb)
    val latestOnFrameSample by rememberUpdatedState(onFrameSample)
    var timeSec by remember { mutableFloatStateOf(0f) }
    var displayAmplitude by remember { mutableFloatStateOf(0f) }
    val hasResidualAmplitude by remember { derivedStateOf { displayAmplitude > 0f } }

    val targetPalette = paletteForHandsFreePhase(phase, agentId)
    val primaryColor by animateColorAsState(
        targetValue = targetPalette.primary,
        animationSpec = tween(durationMillis = COLOR_TRANSITION_MS),
        label = "hands_free_scope_primary",
    )
    val secondaryColor by animateColorAsState(
        targetValue = targetPalette.secondary,
        animationSpec = tween(durationMillis = COLOR_TRANSITION_MS),
        label = "hands_free_scope_secondary",
    )
    val ambientColor by animateColorAsState(
        targetValue = targetPalette.ambient,
        animationSpec = tween(durationMillis = COLOR_TRANSITION_MS),
        label = "hands_free_scope_ambient",
    )

    val normRmsNow = HandsFreeOscilloscopeMath.normalizeRmsDb(voiceRmsDb)
    val shouldAnimate = phaseNeedsContinuousAnimation(phase, normRmsNow) || hasResidualAmplitude

    LaunchedEffect(shouldAnimate) {
        if (!shouldAnimate) return@LaunchedEffect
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
                val normRms = HandsFreeOscilloscopeMath.normalizeRmsDb(latestRms)
                val targetAmp = HandsFreeOscilloscopeMath.targetEnvelope(latestPhase, normRms, timeSec)
                displayAmplitude = HandsFreeOscilloscopeMath.smoothAmplitude(displayAmplitude, targetAmp, dt)
                latestOnFrameSample?.invoke(displayAmplitude, timeSec)
            }
        }
    }

    val tracePaths = remember { Array(2) { Path() } }

    Canvas(modifier = modifier.fillMaxSize()) {
        val w = size.width
        val h = size.height
        if (w <= 0f || h <= 0f) return@Canvas
        val centerY = h * 0.5f
        val maxDeflection = (h * 0.16f).coerceAtMost(w * 0.22f)

        drawCalmAmbientGlow(
            center = Offset(w * 0.5f, centerY),
            radius = minOf(w, h) * 0.48f,
            ambientColor = ambientColor,
            amplitude = displayAmplitude,
        )

        if (displayAmplitude > STILL_AMPLITUDE_EPSILON) {
            drawCalmHorizonLine(w = w, centerY = centerY, accent = primaryColor, alpha = 0.08f)
            val frame = OscilloscopeFrame(w, centerY, maxDeflection, phase, displayAmplitude, timeSec)
            buildOscilloscopePath(tracePaths[1], frame, 1)
            buildOscilloscopePath(tracePaths[0], frame, 0)
            drawPath(
                path = tracePaths[1],
                brush = horizontalFadeBrush(secondaryColor.copy(alpha = 0.22f), w),
                style = Stroke(width = 1.3.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round),
            )
            drawMinimalPrimaryRibbon(
                path = tracePaths[0],
                primaryColor = primaryColor,
                width = w,
            )
        } else {
            drawStillHorizonState(
                w = w,
                centerY = centerY,
                phase = phase,
                primaryColor = primaryColor,
                timeSec = timeSec,
            )
        }
    }
}

private fun horizontalFadeBrush(color: Color, width: Float): Brush = Brush.horizontalGradient(
    colorStops = arrayOf(
        0.00f to Color.Transparent,
        0.16f to color,
        0.84f to color,
        1.00f to Color.Transparent,
    ),
    startX = 0f,
    endX = width.coerceAtLeast(1f),
)

private fun DrawScope.drawCalmAmbientGlow(
    center: Offset,
    radius: Float,
    ambientColor: Color,
    amplitude: Float,
) {
    val glowAlpha = (0.10f + 0.14f * amplitude).coerceIn(0f, 0.24f)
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

private fun DrawScope.drawCalmHorizonLine(
    w: Float,
    centerY: Float,
    accent: Color,
    alpha: Float,
    strokeWidthDp: Float = 1.5f,
    pathEffect: PathEffect? = null,
) {
    drawLine(
        brush = horizontalFadeBrush(accent.copy(alpha = alpha), w),
        start = Offset(0f, centerY),
        end = Offset(w, centerY),
        strokeWidth = strokeWidthDp.dp.toPx(),
        cap = StrokeCap.Round,
        pathEffect = pathEffect,
    )
}

internal fun stillHorizonMinimumCoreAlpha(phase: HandsFreePhase): Float = when (phase) {
    HandsFreePhase.DISCONNECTED -> 0.74f
    HandsFreePhase.PAUSED -> 0.72f
    HandsFreePhase.READY -> 0.80f
    HandsFreePhase.LISTENING -> 0.78f
    HandsFreePhase.THINKING -> 0.90f
    HandsFreePhase.NEEDS_INPUT -> 0.52f
    HandsFreePhase.SPEAKING -> 0.70f
}

private fun DrawScope.drawStillHorizonState(
    w: Float,
    centerY: Float,
    phase: HandsFreePhase,
    primaryColor: Color,
    timeSec: Float,
) {
    val coreAlpha = stillHorizonMinimumCoreAlpha(phase)
    when (phase) {
        HandsFreePhase.DISCONNECTED -> {
            val dash = PathEffect.dashPathEffect(floatArrayOf(10.dp.toPx(), 10.dp.toPx()), 0f)
            drawCalmHorizonLine(w, centerY, primaryColor, alpha = coreAlpha, strokeWidthDp = 1.8f, pathEffect = dash)
        }
        HandsFreePhase.PAUSED -> {
            drawCalmHorizonLine(w, centerY, primaryColor, alpha = coreAlpha, strokeWidthDp = 1.6f)
        }
        HandsFreePhase.READY -> {
            drawCalmHorizonLine(w, centerY, primaryColor, alpha = coreAlpha, strokeWidthDp = 1.8f)
        }
        HandsFreePhase.LISTENING -> {
            // Completely still, crisp quiet horizon ready to rise the instant you speak.
            drawCalmHorizonLine(w, centerY, primaryColor, alpha = 0.14f, strokeWidthDp = 6f)
            drawCalmHorizonLine(w, centerY, primaryColor, alpha = coreAlpha, strokeWidthDp = 2.0f)
        }
        HandsFreePhase.THINKING -> {
            // Flat quiet line with a single slow, serene luminous shimmer gliding left to right (~3.8s cycle).
            drawCalmHorizonLine(w, centerY, primaryColor, alpha = 0.24f, strokeWidthDp = 1.5f)
            val centerNorm = 0.5f + 0.32f * sin(timeSec * 1.65f)
            val startStop = (centerNorm - 0.16f).coerceIn(0f, 1f)
            val endStop = (centerNorm + 0.16f).coerceIn(0f, 1f)
            val pulseBrush = Brush.horizontalGradient(
                colorStops = arrayOf(
                    0f to Color.Transparent,
                    startStop to Color.Transparent,
                    centerNorm.coerceIn(0f, 1f) to primaryColor.copy(alpha = coreAlpha),
                    endStop to Color.Transparent,
                    1f to Color.Transparent,
                ),
                startX = 0f,
                endX = w.coerceAtLeast(1f),
            )
            drawLine(
                brush = pulseBrush,
                start = Offset(0f, centerY),
                end = Offset(w, centerY),
                strokeWidth = 2.4.dp.toPx(),
                cap = StrokeCap.Round,
            )
        }
        HandsFreePhase.NEEDS_INPUT -> {
            // Flat calm horizon with a slow, warm center luminance breath (~3.4s cycle).
            val breath = 0.5f + 0.5f * sin(timeSec * 1.85f)
            drawCalmHorizonLine(w, centerY, primaryColor, alpha = 0.16f + 0.14f * breath, strokeWidthDp = 6f)
            drawCalmHorizonLine(w, centerY, primaryColor, alpha = coreAlpha + 0.38f * breath, strokeWidthDp = 2.0f)
        }
        HandsFreePhase.SPEAKING -> {
            drawCalmHorizonLine(w, centerY, primaryColor, alpha = coreAlpha, strokeWidthDp = 2.0f)
        }
    }
}

private data class OscilloscopeFrame(
    val width: Float,
    val centerY: Float,
    val maxDeflection: Float,
    val phase: HandsFreePhase,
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
        val sample = HandsFreeOscilloscopeMath.sampleWaveY(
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

private fun DrawScope.drawMinimalPrimaryRibbon(
    path: Path,
    primaryColor: Color,
    width: Float,
) {
    drawPath(
        path = path,
        brush = horizontalFadeBrush(primaryColor.copy(alpha = 0.14f), width),
        style = Stroke(width = 7.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round),
    )
    drawPath(
        path = path,
        brush = horizontalFadeBrush(primaryColor.copy(alpha = 0.90f), width),
        style = Stroke(width = 2.2.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round),
    )
}
