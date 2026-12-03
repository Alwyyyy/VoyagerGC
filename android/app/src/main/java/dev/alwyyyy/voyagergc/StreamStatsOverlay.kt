package dev.alwyyyy.voyagergc

import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.FilterChip
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.util.Locale

data class LiveStreamTelemetry(
    val width: Int = 0,
    val height: Int = 0,
    val codecLabel: String = "H.264",
    val acceptedFps: Double = 0.0,
    val renderedFps: Double = 0.0,
    val targetFps: Int = 60,
    val rttMs: Double = 0.0,
    val jitterMs: Double = 0.0,
    val decodeMs: Double = 0.0,
    val queuedFrames: Int = 0,
    val droppedFrames: Long = 0L,
    val packetLossPct: Double = 0.0,
    val frameLossPct: Double = 0.0,
    val fecRecoveriesPerSec: Double = 0.0,
    val bitrateKbps: Int = 0,
    val fecPct: Int = 0,
    val connectionPath: String = "LAN Direct",
    val pacerLabel: String = "Raw",
    val fullRange: Boolean = false,
    val hdr: Boolean = false,
)

data class PostStreamLatencyReport(
    val title: String,
    val resolution: String,
    val codecLabel: String,
    val connectionPath: String,
    val durationMs: Long,
    val avgFps: Double,
    val avgRttMs: Double,
    val avgJitterMs: Double,
    val avgDecodeMs: Double,
    val avgPacketLossPct: Double,
    val droppedFrames: Long,
)

@Composable
fun StreamStatsHud(
    telemetry: LiveStreamTelemetry,
    warningNote: String,
    strings: VoyagerStrings,
    accent: Color,
    modifier: Modifier = Modifier,
) {
    val shape = RoundedCornerShape(14.dp)
    Column(
        modifier.widthIn(max = 330.dp).clip(shape)
            .background(Color(0xDA10141D))
            .border(1.dp, Color.White.copy(alpha = 0.14f), shape)
            .padding(horizontal = 12.dp, vertical = 9.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Text(
            "${telemetry.width} × ${telemetry.height}  ·  ${telemetry.codecLabel}  ·  ${telemetry.connectionPath}",
            color = Color(0xFFC5CDDA), fontSize = 10.sp, maxLines = 1,
        )
        Row(horizontalArrangement = Arrangement.spacedBy(17.dp)) {
            HudMetric(strings.statFps, "%.1f / %d".format(Locale.ROOT, telemetry.renderedFps, telemetry.targetFps), accent)
            HudMetric("RTT / Jitter", "%.0f / %.1f ms".format(Locale.ROOT, telemetry.rttMs, telemetry.jitterMs), Color.White)
            HudMetric(strings.statDecode, "%.1f ms".format(Locale.ROOT, telemetry.decodeMs), Color.White)
        }
        Text(
            "RX %.1f FPS  ·  %.1f%% %s  ·  %d kbps  ·  FEC %d%%".format(
                Locale.ROOT, telemetry.acceptedFps, maxOf(telemetry.packetLossPct, telemetry.frameLossPct),
                strings.statLoss, telemetry.bitrateKbps, telemetry.fecPct,
            ),
            color = Color(0xFFC5CDDA), fontSize = 9.sp,
            fontFamily = FontFamily.Monospace, maxLines = 1,
        )
        if (warningNote.isNotBlank()) {
            Text(warningNote, color = Color(0xFFFFD08A), fontSize = 10.sp, maxLines = 2)
        }
    }
}

@Composable
private fun HudMetric(label: String, value: String, color: Color) {
    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Text(label, color = Color(0xFFC5CDDA), fontSize = 9.sp)
        Text(value, color = color, fontSize = 12.sp, fontFamily = FontFamily.Monospace,
            fontWeight = FontWeight.SemiBold)
    }
}

@Composable
internal fun InGameSettingsScreen(
    strings: VoyagerStrings,
    settings: MoonlightSettingsState,
    statsOn: Boolean,
    isTouchMouseMode: Boolean,
    background: Color,
    accent: Color,
    accentInk: Color,
    onSelectTouchMouseMode: (Boolean) -> Unit,
    onOpenKeyboard: () -> Unit,
    onSettingsChange: (MoonlightSettingsState) -> Unit,
    onToggleStats: (Boolean) -> Unit,
    onResume: () -> Unit,
    onEdit: () -> Unit,
    onExit: () -> Unit,
) {
    Surface(
        modifier = Modifier.fillMaxSize(),
        color = background,
        contentColor = Color.White,
    ) {
        Box(
            modifier = Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.safeDrawing),
            contentAlignment = Alignment.TopCenter,
        ) {
            Column(
                modifier = Modifier.widthIn(max = 720.dp).fillMaxSize().padding(horizontal = 20.dp),
            ) {
                Text(
                    text = strings.inGamePauseTitle,
                    modifier = Modifier.padding(vertical = 12.dp),
                    fontSize = 22.sp,
                    fontWeight = FontWeight.Bold,
                )
                HorizontalDivider(color = Color.White.copy(alpha = 0.15f))
                Column(
                    modifier = Modifier.weight(1f).fillMaxWidth()
                        .verticalScroll(rememberScrollState()).padding(vertical = 12.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Text(
                        text = strings.controlModeTitle,
                        fontSize = 13.sp,
                        fontWeight = FontWeight.Bold,
                        color = Color.White.copy(alpha = 0.78f),
                    )
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        val ctrlSelected = !isTouchMouseMode
                        Button(
                            onClick = { onSelectTouchMouseMode(false) },
                            modifier = Modifier.weight(1f).height(44.dp),
                            colors = ButtonDefaults.buttonColors(
                                containerColor = if (ctrlSelected) accent else Color(0xFF1F2430),
                                contentColor = if (ctrlSelected) accentInk else Color.White,
                            ),
                            shape = RoundedCornerShape(10.dp),
                        ) {
                            Text(strings.controlModeController, fontWeight = FontWeight.Bold, fontSize = 13.sp)
                        }
                        Button(
                            onClick = { onSelectTouchMouseMode(true) },
                            modifier = Modifier.weight(1f).height(44.dp),
                            colors = ButtonDefaults.buttonColors(
                                containerColor = if (isTouchMouseMode) accent else Color(0xFF1F2430),
                                contentColor = if (isTouchMouseMode) accentInk else Color.White,
                            ),
                            shape = RoundedCornerShape(10.dp),
                        ) {
                            Text(strings.controlModeTouchMouse, fontWeight = FontWeight.Bold, fontSize = 13.sp)
                        }
                    }
                    OutlinedButton(
                        onClick = onOpenKeyboard,
                        modifier = Modifier.fillMaxWidth().height(42.dp),
                        shape = RoundedCornerShape(10.dp),
                    ) {
                        Text(strings.openKeyboardBtn, fontWeight = FontWeight.SemiBold)
                    }
                    HorizontalDivider(color = Color.White.copy(alpha = 0.12f))
                    PauseSensitivity(strings.inGameTouchSensitivity, settings.cameraSensitivity, accent) {
                        onSettingsChange(settings.copy(cameraSensitivity = it))
                    }
                    PauseToggle(strings.motionSensorsTitle, settings.enableMotionSensors) { enabled ->
                        onSettingsChange(settings.copy(
                            enableMotionSensors = enabled,
                            emulateMotionWithPhoneGyro = enabled || settings.emulateMotionWithPhoneGyro,
                        ))
                    }
                    if (settings.enableMotionSensors) {
                        PauseToggle(strings.emulateMotionTitle, settings.emulateMotionWithPhoneGyro) {
                            onSettingsChange(settings.copy(emulateMotionWithPhoneGyro = it))
                        }
                    }
                    PauseSensitivity(strings.gyroSensTitle, settings.gyroSensitivity, accent) {
                        onSettingsChange(settings.copy(gyroSensitivity = it))
                    }
                    PauseToggle(strings.showStatsTitle, statsOn, onToggleStats)
                    PauseToggle(strings.catOnScreen, settings.showOnScreenControls) {
                        onSettingsChange(settings.copy(showOnScreenControls = it))
                    }
                    HorizontalDivider()
                    PauseToggle(strings.autoSprintForwardTitle, settings.autoSprintForward) {
                        onSettingsChange(settings.copy(autoSprintForward = it))
                    }
                    PauseToggle(strings.sprintPopupLockTitle, settings.sprintLockPopup) {
                        onSettingsChange(settings.copy(sprintLockPopup = it))
                    }
                    if (settings.autoSprintForward || settings.sprintLockPopup) {
                        Text(strings.autoSprintBtnTitle)
                        Row(
                            Modifier.horizontalScroll(rememberScrollState()),
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            for (button in listOf("L3", "A", "B", "X", "Y", "LB", "RB", "LT", "RT")) {
                                FilterChip(
                                    selected = settings.autoSprintButton == button,
                                    onClick = { onSettingsChange(settings.copy(autoSprintButton = button)) },
                                    label = { Text(button) },
                                )
                            }
                        }
                        PauseToggle(strings.autoSprintPulse, settings.autoSprintBehavior == "pulse") {
                            onSettingsChange(settings.copy(autoSprintBehavior = if (it) "pulse" else "hold"))
                        }
                    }
                    OutlinedButton(onClick = onEdit) { Text(strings.openLayoutEditorBtn) }
                }
                HorizontalDivider(color = Color.White.copy(alpha = 0.15f))
                Row(
                    modifier = Modifier.fillMaxWidth().padding(vertical = 6.dp),
                    horizontalArrangement = Arrangement.spacedBy(12.dp, Alignment.End),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    TextButton(onClick = onExit) { Text(strings.inGameExit, color = accent) }
                    Button(
                        onClick = onResume,
                        colors = ButtonDefaults.buttonColors(containerColor = accent, contentColor = accentInk),
                    ) {
                        Text(strings.inGameResume)
                    }
                }
            }
        }
    }
}

@Composable
private fun PauseToggle(label: String, checked: Boolean, onChange: (Boolean) -> Unit) {
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Text(label, Modifier.weight(1f).padding(end = 8.dp))
        Switch(checked = checked, onCheckedChange = onChange)
    }
}

@Composable
private fun PauseSensitivity(label: String, value: Float, accent: Color, onChange: (Float) -> Unit) {
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
        Text(label)
        Text("%.2f\u00D7".format(Locale.ROOT, value), fontFamily = FontFamily.Monospace)
    }
    Slider(value = value, onValueChange = onChange, valueRange = 0.3f..8f,
        colors = SliderDefaults.colors(activeTrackColor = accent, thumbColor = accent))
}

@Composable
private fun StatRow(label: String, value: String, valueColor: Color) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = label,
            color = Color(0xFFA3A8B5),
            fontSize = 11.sp,
            fontWeight = FontWeight.Medium,
        )
        Text(
            text = value,
            color = valueColor,
            fontSize = 11.sp,
            fontWeight = FontWeight.Bold,
            fontFamily = FontFamily.Monospace,
        )
    }
}

/**
 * Post-stream latency summary dialog displayed after exiting a stream session.
 */
@Composable
fun PostStreamLatencyDialog(
    report: PostStreamLatencyReport,
    strings: VoyagerStrings = stringsFor(AppLanguage.EN),
    playGreen: Color,
    accent: Color,
    surface: Color,
    border: Color,
    onDismiss: () -> Unit,
) {
    val totalSecs = (report.durationMs / 1000L).coerceAtLeast(1L)
    val mins = totalSecs / 60L
    val secs = totalSecs % 60L
    val durationLabel = if (mins > 0) "${mins}m ${secs}s" else "${secs}s"
    val totalLatencyMs = report.avgRttMs + report.avgDecodeMs

    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = surface,
        titleContentColor = Color.White,
        textContentColor = Color.White,
        title = {
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(strings.summaryTitle, fontSize = 18.sp, fontWeight = FontWeight.ExtraBold)
                Text(
                    text = "${report.title} · ${report.resolution} · ${report.codecLabel} · $durationLabel",
                    color = Color(0xFFA3A8B5),
                    fontSize = 12.sp,
                )
            }
        },
        text = {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(10.dp))
                    .background(Color(0xFF151619))
                    .border(1.dp, border, RoundedCornerShape(10.dp))
                    .padding(12.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                StatRow(
                    strings.summaryEstLatency,
                    String.format(Locale.US, "%.1f ms", totalLatencyMs),
                    if (totalLatencyMs <= 25.0) accent else Color(0xFFF59E0B),
                )
                StatRow(
                    strings.summaryAvgRtt,
                    String.format(Locale.US, "%.1f ms (±%.1f ms)", report.avgRttMs, report.avgJitterMs),
                    Color.White,
                )
                StatRow(
                    strings.summaryAvgDecode,
                    String.format(Locale.US, "%.2f ms", report.avgDecodeMs),
                    Color.White,
                )
                StatRow(
                    strings.summaryAvgFps,
                    String.format(Locale.US, "%.1f fps", report.avgFps),
                    accent,
                )
                StatRow(
                    strings.summaryLossDrops,
                    String.format(Locale.US, "%.2f%% · %d frames", report.avgPacketLossPct, report.droppedFrames),
                    if (report.droppedFrames == 0L && report.avgPacketLossPct < 0.5) accent else Color(0xFFF59E0B),
                )
                StatRow(strings.summaryPath, report.connectionPath, Color(0xFFD7DBE5))
            }
        },
        confirmButton = {
            Button(
                onClick = onDismiss,
                colors = ButtonDefaults.buttonColors(containerColor = playGreen, contentColor = Color.White),
                shape = RoundedCornerShape(8.dp),
            ) {
                Text(strings.done, fontWeight = FontWeight.Bold)
            }
        },
    )
}
