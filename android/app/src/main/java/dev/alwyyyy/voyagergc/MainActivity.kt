package dev.alwyyyy.voyagergc

import android.os.Build
import android.os.Bundle
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

private enum class ConsoleView { LIBRARY, SPLASH_LOADING, IN_GAME }

private enum class MobileLaunchMode(val label: String) {
    PRIVATE_MONITOR_OFF("Private (Monitor Off)"),
    GHOST_BACKGROUND("Ghost (Second Screen)"),
}

private data class LibraryGameCard(
    val title: String,
    val tag: String,
    val launchTarget: String,
)

class MainActivity : ComponentActivity() {
    private lateinit var gamepadHandler: GamepadHandler

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        // Extend edge-to-edge into camera cutout so 20:9 displays fill without side black bars.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            window.attributes.layoutInDisplayCutoutMode =
                WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
        }
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)

        val decoderCaps = VoyagerBridge.probeHardwareDecoder()
        val nativeLoaded = VoyagerBridge.tryLoadNativeEngine()

        gamepadHandler = GamepadHandler {
            // Forward compact GamepadState directly to Rust JNI transport session.
        }

        setContent {
            VoyagerConsoleRoot(decoderCaps = decoderCaps, nativeLoaded = nativeLoaded)
        }
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (gamepadHandler.handleKeyEvent(event)) return true
        return super.dispatchKeyEvent(event)
    }

    override fun dispatchGenericMotionEvent(event: MotionEvent): Boolean {
        if (gamepadHandler.handleMotionEvent(event)) return true
        return super.dispatchGenericMotionEvent(event)
    }
}

@Composable
private fun VoyagerConsoleRoot(
    decoderCaps: HardwareDecoderCapabilities,
    nativeLoaded: Boolean,
) {
    var view by remember { mutableStateOf(ConsoleView.LIBRARY) }
    var selectedMode by remember { mutableStateOf(MobileLaunchMode.PRIVATE_MONITOR_OFF) }
    var activeGame by remember { mutableStateOf<LibraryGameCard?>(null) }
    var showAddDialog by remember { mutableStateOf(false) }
    var newGameTitle by remember { mutableStateOf("") }
    var newGameExe by remember { mutableStateOf("") }

    val games = remember {
        mutableStateListOf(
            LibraryGameCard("Resident Evil 3", "Steam / Auto-Scan", "steam://rungameid/952060"),
            LibraryGameCard("DAVE THE DIVER", "Steam / Auto-Scan", "steam://rungameid/1868140"),
            LibraryGameCard("Stardew Valley", "Steam / Auto-Scan", "steam://rungameid/413150"),
        )
    }

    val bg = Color(0xFF0A0E17)
    val surface = Color(0xFF141B2D)
    val accent = Color(0xFF38BDF8)

    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(bg)
            .padding(horizontal = 24.dp, vertical = 16.dp),
    ) {
        when (view) {
            ConsoleView.LIBRARY -> {
                Column(modifier = Modifier.fillMaxSize(), verticalArrangement = Arrangement.SpaceBetween) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Column {
                            Text(
                                text = "VOYAGER GC",
                                color = Color.White,
                                fontSize = 22.sp,
                                fontWeight = FontWeight.Bold,
                                letterSpacing = 2.sp,
                            )
                            Text(
                                text = "${decoderCaps.modelName} | Safe Cap: ${decoderCaps.maxWidth}x${decoderCaps.maxHeight} @ ${decoderCaps.maxFpsAt1080p}fps | Core: ${if (nativeLoaded) "Rust JNI" else "Ready"}",
                                color = Color(0xFF94A3B8),
                                fontSize = 12.sp,
                            )
                        }

                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            MobileLaunchMode.entries.forEach { mode ->
                                val active = selectedMode == mode
                                Box(
                                    modifier = Modifier
                                        .background(
                                            if (active) accent.copy(alpha = 0.2f) else surface,
                                            RoundedCornerShape(8.dp),
                                        )
                                        .border(
                                            1.dp,
                                            if (active) accent else Color(0xFF23304A),
                                            RoundedCornerShape(8.dp),
                                        )
                                        .clickable { selectedMode = mode }
                                        .padding(horizontal = 12.dp, vertical = 8.dp),
                                ) {
                                    Text(
                                        text = mode.label,
                                        color = if (active) accent else Color(0xFFCBD5E1),
                                        fontSize = 12.sp,
                                    )
                                }
                            }
                            Box(
                                modifier = Modifier
                                    .background(surface, RoundedCornerShape(8.dp))
                                    .border(1.dp, Color(0xFF334155), RoundedCornerShape(8.dp))
                                    .clickable { showAddDialog = true }
                                    .padding(horizontal = 12.dp, vertical = 8.dp),
                            ) {
                                Text(text = "+ Add Game", color = Color.White, fontSize = 12.sp)
                            }
                        }
                    }

                    LazyRow(
                        horizontalArrangement = Arrangement.spacedBy(16.dp),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        items(games) { game ->
                            Column(
                                modifier = Modifier
                                    .width(210.dp)
                                    .height(155.dp)
                                    .background(surface, RoundedCornerShape(14.dp))
                                    .border(1.dp, Color(0xFF26344F), RoundedCornerShape(14.dp))
                                    .clickable {
                                        activeGame = game
                                        view = ConsoleView.SPLASH_LOADING
                                    }
                                    .padding(16.dp),
                                verticalArrangement = Arrangement.SpaceBetween,
                            ) {
                                Text(game.tag, color = accent, fontSize = 11.sp)
                                Column {
                                    Text(
                                        game.title,
                                        color = Color.White,
                                        fontSize = 17.sp,
                                        fontWeight = FontWeight.SemiBold,
                                    )
                                    Spacer(modifier = Modifier.height(6.dp))
                                    Text("Tap / Press A to Play", color = Color(0xFF94A3B8), fontSize = 12.sp)
                                }
                            }
                        }
                    }

                    Text(
                        text = "Zero-Desktop Mode | LAN Direct + WAN STUN P2P | Dynamic XOR-FEC Active",
                        color = Color(0xFF64748B),
                        fontSize = 12.sp,
                    )
                }
            }

            ConsoleView.SPLASH_LOADING -> {
                Column(
                    modifier = Modifier.fillMaxSize(),
                    verticalArrangement = Arrangement.Center,
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    Text(
                        text = activeGame?.title ?: "Voyager GC",
                        color = Color.White,
                        fontSize = 30.sp,
                        fontWeight = FontWeight.Bold,
                    )
                    Spacer(modifier = Modifier.height(10.dp))
                    Text(
                        text = "Starting game on host (${selectedMode.label}): desktop stays hidden until window renders.",
                        color = Color(0xFF94A3B8),
                        fontSize = 14.sp,
                    )
                    Spacer(modifier = Modifier.height(20.dp))
                    Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        Button(onClick = { view = ConsoleView.IN_GAME }) {
                            Text("Enter Stream Surface")
                        }
                        OutlinedButton(onClick = { view = ConsoleView.LIBRARY }) {
                            Text("Back to Library")
                        }
                    }
                }
            }

            ConsoleView.IN_GAME -> {
                Box(modifier = Modifier.fillMaxSize()) {
                    Text(
                        text = "${activeGame?.title ?: "Session"} | Surface Active | XOR-FEC + ABR",
                        color = Color(0xFF94A3B8),
                        fontSize = 12.sp,
                        modifier = Modifier
                            .align(Alignment.TopStart)
                            .background(Color(0xAA0A0E17), RoundedCornerShape(6.dp))
                            .padding(horizontal = 10.dp, vertical = 6.dp),
                    )
                    OutlinedButton(
                        onClick = { view = ConsoleView.LIBRARY },
                        modifier = Modifier.align(Alignment.TopEnd),
                    ) {
                        Text("Exit Session")
                    }
                }
            }
        }

        if (showAddDialog) {
            AlertDialog(
                onDismissRequest = { showAddDialog = false },
                title = { Text("Add Custom Game") },
                text = {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        OutlinedTextField(
                            value = newGameTitle,
                            onValueChange = { newGameTitle = it },
                            label = { Text("Game Title") },
                            singleLine = true,
                        )
                        OutlinedTextField(
                            value = newGameExe,
                            onValueChange = { newGameExe = it },
                            label = { Text("Host Executable Path") },
                            singleLine = true,
                        )
                    }
                },
                confirmButton = {
                    Button(onClick = {
                        if (newGameTitle.isNotBlank() && newGameExe.isNotBlank()) {
                            games.add(LibraryGameCard(newGameTitle.trim(), "Manual", newGameExe.trim()))
                            newGameTitle = ""
                            newGameExe = ""
                            showAddDialog = false
                        }
                    }) {
                        Text("Add")
                    }
                },
                dismissButton = {
                    TextButton(onClick = { showAddDialog = false }) {
                        Text("Cancel")
                    }
                },
            )
        }
    }
}
