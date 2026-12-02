package dev.alwyyyy.voyagergc

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.scaleOut
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Text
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

/**
 * Collapsible top-right performance telemetry pop-up card shown during streaming.
 */
@Composable
fun TopRightStatsPopup(
    expanded: Boolean,
    telemetry: LiveStreamTelemetry,
    warningNote: String,
    touchControlsOn: Boolean,
    accent: Color,
    border: Color,
    onToggleExpanded: () -> Unit,
    onCyclePacer: () -> Unit,
    onToggleTouch: () -> Unit,
    onExitStream: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val fpsValue = telemetry.acceptedFps.toInt().coerceAtLeast(0)
    val fpsColor = when {
        telemetry.targetFps <= 0 || fpsValue == 0 -> Color(0xFFD7DBE5)
        fpsValue >= (telemetry.targetFps * 0.90) -> Color(0xFF34D399)
        fpsValue >= (telemetry.targetFps * 0.70) -> Color(0xFFF59E0B)
        else -> Color(0xFFEF4444)
    }
    val rttColor = when {
        telemetry.rttMs <= 18.0 -> Color(0xFF34D399)
        telemetry.rttMs <= 45.0 -> Color(0xFFF59E0B)
        else -> Color(0xFFEF4444)
    }
    val lossColor = when {
        telemetry.packetLossPct <= 0.5 -> Color(0xFF34D399)
        telemetry.packetLossPct <= 3.0 -> Color(0xFFF59E0B)
        else -> Color(0xFFEF4444)
    }

    Column(
        modifier = modifier.padding(10.dp),
        horizontalAlignment = Alignment.End,
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        // Compact always-reachable top-right action bar
        Row(
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(
                modifier = Modifier
                    .height(34.dp)
                    .clip(RoundedCornerShape(8.dp))
                    .background(Color(0xD9151619))
                    .border(1.dp, if (expanded) accent else border, RoundedCornerShape(8.dp))
                    .clickable(onClick = onToggleExpanded)
                    .padding(horizontal = 10.dp),
                contentAlignment = Alignment.Center,
            ) {
                Row(
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Box(
                        modifier = Modifier
                            .size(7.dp)
                            .clip(CircleShape)
                            .background(rttColor),
                    )
                    Text(
                        text = if (expanded) "Stats v" else "${fpsValue}fps · ${telemetry.rttMs.toInt()}ms",
                        color = Color.White,
                        fontSize = 11.sp,
                        fontWeight = FontWeight.Bold,
                        fontFamily = FontFamily.Monospace,
                    )
                }
            }

            Box(
                modifier = Modifier
                    .height(34.dp)
                    .clip(RoundedCornerShape(8.dp))
                    .background(Color(0xD9991B1B))
                    .border(1.dp, Color(0xFFEF4444), RoundedCornerShape(8.dp))
                    .clickable(onClick = onExitStream)
                    .padding(horizontal = 10.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text("Exit", color = Color.White, fontSize = 11.sp, fontWeight = FontWeight.Bold)
            }
        }

        // Expandable Pop-up Card in Top-Right corner
        AnimatedVisibility(
            visible = expanded,
            enter = fadeIn() + scaleIn(initialScale = 0.94f),
            exit = fadeOut() + scaleOut(targetScale = 0.94f),
        ) {
            Column(
                modifier = Modifier
                    .width(268.dp)
                    .clip(RoundedCornerShape(12.dp))
                    .background(Color(0xE6151619))
                    .border(1.dp, border, RoundedCornerShape(12.dp))
                    .padding(12.dp),
                verticalArrangement = Arrangement.spacedBy(7.dp),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = "PERFORMANCE STATS",
                        color = accent,
                        fontSize = 10.sp,
                        fontWeight = FontWeight.ExtraBold,
                        letterSpacing = 0.8.sp,
                    )
                    Text(
                        text = telemetry.connectionPath,
                        color = Color(0xFFA3A8B5),
                        fontSize = 10.sp,
                        fontWeight = FontWeight.SemiBold,
                    )
                }

                val resStr = if (telemetry.width > 0 && telemetry.height > 0) {
                    "${telemetry.width}x${telemetry.height}"
                } else {
                    "Negotiating"
                }
                val colorFlags = buildList {
                    if (telemetry.fullRange) add("Full")
                    if (telemetry.hdr) add("HDR")
                }.joinToString("/")
                val codecDesc = if (colorFlags.isNotEmpty()) {
                    "${telemetry.codecLabel} ($colorFlags)"
                } else {
                    telemetry.codecLabel
                }

                StatRow("Video", "$resStr · $codecDesc", Color.White)
                StatRow(
                    "Frame Rate",
                    String.format(Locale.US, "%.1f / %d fps", telemetry.acceptedFps, telemetry.targetFps),
                    fpsColor,
                )
                StatRow(
                    "Network RTT",
                    String.format(Locale.US, "%.1f ms (±%.1f ms)", telemetry.rttMs, telemetry.jitterMs),
                    rttColor,
                )
                StatRow(
                    "Decode",
                    String.format(Locale.US, "%.2f ms (Q:%d)", telemetry.decodeMs, telemetry.queuedFrames),
                    if (telemetry.decodeMs <= 12.0) Color(0xFF34D399) else Color(0xFFF59E0B),
                )
                StatRow(
                    "Bitrate / FEC",
                    String.format(
                        Locale.US,
                        "%.1f Mbps · FEC %d%% (%.0f/s)",
                        telemetry.bitrateKbps / 1000.0,
                        telemetry.fecPct,
                        telemetry.fecRecoveriesPerSec,
                    ),
                    Color.White,
                )
                StatRow(
                    "Loss / Drops",
                    String.format(
                        Locale.US,
                        "%.1f%% loss · %d drops",
                        maxOf(telemetry.packetLossPct, telemetry.frameLossPct),
                        telemetry.droppedFrames,
                    ),
                    lossColor,
                )

                if (warningNote.isNotBlank()) {
                    Text(
                        text = warningNote,
                        color = Color(0xFFF59E0B),
                        fontSize = 10.sp,
                        fontWeight = FontWeight.SemiBold,
                    )
                }

                HorizontalDivider(color = border)

                // Quick in-game controls inside pop-up
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Box(
                        modifier = Modifier
                            .weight(1f)
                            .height(32.dp)
                            .clip(RoundedCornerShape(6.dp))
                            .background(Color(0xFF23252B))
                            .border(1.dp, border, RoundedCornerShape(6.dp))
                            .clickable(onClick = onCyclePacer),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            text = "Pacer: ${telemetry.pacerLabel}",
                            color = Color.White,
                            fontSize = 10.sp,
                            fontWeight = FontWeight.SemiBold,
                        )
                    }
                    Box(
                        modifier = Modifier
                            .weight(1f)
                            .height(32.dp)
                            .clip(RoundedCornerShape(6.dp))
                            .background(if (touchControlsOn) Color(0x330E7C5A) else Color(0xFF23252B))
                            .border(1.dp, if (touchControlsOn) accent else border, RoundedCornerShape(6.dp))
                            .clickable(onClick = onToggleTouch),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            text = if (touchControlsOn) "Touch: ON" else "Touch: OFF",
                            color = if (touchControlsOn) accent else Color.White,
                            fontSize = 10.sp,
                            fontWeight = FontWeight.SemiBold,
                        )
                    }
                }
            }
        }
    }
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
                Text("Ringkasan Latency Stream", fontSize = 18.sp, fontWeight = FontWeight.ExtraBold)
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
                    "Est. Total Latency",
                    String.format(Locale.US, "%.1f ms", totalLatencyMs),
                    if (totalLatencyMs <= 25.0) accent else Color(0xFFF59E0B),
                )
                StatRow(
                    "Rata-rata Network RTT",
                    String.format(Locale.US, "%.1f ms (±%.1f ms)", report.avgRttMs, report.avgJitterMs),
                    Color.White,
                )
                StatRow(
                    "Rata-rata Decode",
                    String.format(Locale.US, "%.2f ms", report.avgDecodeMs),
                    Color.White,
                )
                StatRow(
                    "Rata-rata FPS",
                    String.format(Locale.US, "%.1f fps", report.avgFps),
                    accent,
                )
                StatRow(
                    "Packet Loss / Drops",
                    String.format(Locale.US, "%.2f%% · %d frames", report.avgPacketLossPct, report.droppedFrames),
                    if (report.droppedFrames == 0L && report.avgPacketLossPct < 0.5) accent else Color(0xFFF59E0B),
                )
                StatRow("Jalur Koneksi", report.connectionPath, Color(0xFFD7DBE5))
            }
        },
        confirmButton = {
            Button(
                onClick = onDismiss,
                colors = ButtonDefaults.buttonColors(containerColor = playGreen, contentColor = Color.White),
                shape = RoundedCornerShape(8.dp),
            ) {
                Text("Selesai", fontWeight = FontWeight.Bold)
            }
        },
    )
}
