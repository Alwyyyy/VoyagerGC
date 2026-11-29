package dev.alwyyyy.voyagergc

import android.content.Context
import android.content.pm.ActivityInfo
import android.os.Build
import android.os.Bundle
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import org.json.JSONArray
import org.json.JSONObject
import kotlin.math.roundToInt

private enum class ConsoleView { LIBRARY, SPLASH_LOADING, IN_GAME, QR_SCANNER }

private enum class MobileLaunchMode(val code: Int, val label: String) {
    PRIVATE_MONITOR_OFF(0, "Private"),
    GHOST_BACKGROUND(1, "Ghost"),
    DESKTOP(2, "Desktop"),
}

private data class LibraryGameCard(
    val id: String,
    val title: String,
    val tag: String,
    val launchTarget: String,
)

class MainActivity : ComponentActivity() {
    private lateinit var gamepadHandler: GamepadHandler
    private val videoDecoder = VideoSurfaceDecoder()
    private val audioPlayer = AudioStreamPlayer()
    private var nativeHandle: Long = 0L

    @Suppress("DEPRECATION")
    private fun detectDisplayRefreshHz(): Float {
        val raw = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            display?.refreshRate ?: 60f
        } else {
            windowManager.defaultDisplay?.refreshRate ?: 60f
        }
        return raw.coerceIn(30f, 240f)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            window.attributes.layoutInDisplayCutoutMode =
                WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
        }
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)

        val prefs = getSharedPreferences("voyager_prefs", Context.MODE_PRIVATE)
        val initialSavedTicket = prefs.getString("last_paired_ticket", "") ?: ""

        val decoderCaps = VoyagerBridge.probeHardwareDecoder()
        val nativeLoaded = VoyagerBridge.tryLoadNativeEngine()
        val metrics = resources.displayMetrics
        val screenW = maxOf(metrics.widthPixels, metrics.heightPixels)
        val screenH = minOf(metrics.widthPixels, metrics.heightPixels)
        val displayHz = detectDisplayRefreshHz()
        val hasPhysicalGamepad = VoyagerBridge.detectPhysicalGamepadConnected()

        videoDecoder.setTargetFrameRate(displayHz.roundToInt().coerceIn(30, 120), displayHz)

        val profileJson = VoyagerBridge.buildDeviceProfileJson(
            caps = decoderCaps,
            screenW = screenW,
            screenH = screenH,
            displayRefreshHz = displayHz.roundToInt(),
            bluetoothGamepadActive = hasPhysicalGamepad,
            wifiBand5Ghz = true,
        )

        fun sendGamepadToHost(state: MobileGamepadState) {
            val h = nativeHandle
            if (nativeLoaded && h != 0L) {
                VoyagerBridge.nativeSendGamepad(
                    h,
                    state.buttonsMask,
                    state.leftTrigger,
                    state.rightTrigger,
                    state.leftStickX.toInt(),
                    state.leftStickY.toInt(),
                    state.rightStickX.toInt(),
                    state.rightStickY.toInt(),
                )
            }
        }

        gamepadHandler = GamepadHandler { state -> sendGamepadToHost(state) }

        setContent {
            VoyagerConsoleRoot(
                decoderCaps = decoderCaps,
                nativeLoaded = nativeLoaded,
                profileJson = profileJson,
                displayRefreshHz = displayHz,
                hasPhysicalGamepad = hasPhysicalGamepad,
                initialSavedTicket = initialSavedTicket,
                onSaveTicket = { uri ->
                    prefs.edit().putString("last_paired_ticket", uri).apply()
                },
                onClearSavedTicket = {
                    prefs.edit().remove("last_paired_ticket").apply()
                },
                onRequestLandscape = { landscape ->
                    requestedOrientation = if (landscape) {
                        ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
                    } else {
                        ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
                    }
                },
                videoDecoder = videoDecoder,
                audioPlayer = audioPlayer,
                onSendGamepad = { sendGamepadToHost(it) },
                onHandleChanged = { nativeHandle = it },
                runOnUi = { block -> runOnUiThread(block) },
            )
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

    override fun onDestroy() {
        val h = nativeHandle
        nativeHandle = 0L
        if (h != 0L) {
            try {
                VoyagerBridge.nativeStopSession(h)
            } catch (_: Throwable) {
            }
        }
        videoDecoder.release()
        audioPlayer.release()
        super.onDestroy()
    }
}

@Composable
private fun VoyagerConsoleRoot(
    decoderCaps: HardwareDecoderCapabilities,
    nativeLoaded: Boolean,
    profileJson: String,
    displayRefreshHz: Float,
    hasPhysicalGamepad: Boolean,
    initialSavedTicket: String,
    onSaveTicket: (String) -> Unit,
    onClearSavedTicket: () -> Unit,
    onRequestLandscape: (Boolean) -> Unit,
    videoDecoder: VideoSurfaceDecoder,
    audioPlayer: AudioStreamPlayer,
    onSendGamepad: (MobileGamepadState) -> Unit,
    onHandleChanged: (Long) -> Unit,
    runOnUi: (() -> Unit) -> Unit,
) {
    val panelHzInt = displayRefreshHz.roundToInt().coerceIn(30, 120)
    var view by remember { mutableStateOf(ConsoleView.LIBRARY) }
    var selectedMode by remember { mutableStateOf(MobileLaunchMode.PRIVATE_MONITOR_OFF) }
    var requestedFpsCap by remember { mutableIntStateOf(panelHzInt) }
    var vsyncPacerEnabled by remember { mutableStateOf(true) }
    var showTouchGamepad by remember { mutableStateOf(!hasPhysicalGamepad) }

    var activeGame by remember { mutableStateOf<LibraryGameCard?>(null) }
    var showAddDialog by remember { mutableStateOf(false) }
    var showPairDialog by remember { mutableStateOf(false) }
    var ticketInput by remember { mutableStateOf(initialSavedTicket) }
    var newGameTitle by remember { mutableStateOf("") }
    var newGameExe by remember { mutableStateOf("") }

    var sessionHandle by remember { mutableLongStateOf(0L) }
    var hostStatus by remember {
        mutableStateOf(
            if (initialSavedTicket.isNotBlank()) "Auto-connecting to saved PC..." else "Not paired (Tap Scan QR)",
        )
    }
    var statusBannerNote by remember { mutableStateOf("") }
    var connectionPath by remember { mutableStateOf("Offline") }
    var negotiatedW by remember { mutableIntStateOf(1280) }
    var negotiatedH by remember { mutableIntStateOf(720) }
    var negotiatedFps by remember { mutableIntStateOf(panelHzInt.coerceAtMost(decoderCaps.maxFpsAt1080p)) }
    var liveFps by remember { mutableIntStateOf(0) }
    var liveRttMs by remember { mutableIntStateOf(0) }
    var liveBitrateKbps by remember { mutableIntStateOf(7000) }
    var liveFecPct by remember { mutableIntStateOf(10) }
    var splashStatus by remember { mutableStateOf("Starting game on host...") }

    val games = remember { mutableStateListOf<LibraryGameCard>() }

    val bg = Color(0xFF0D1014)
    val surfaceColor = Color(0xFF141920)
    val borderColor = Color(0xFF26303D)
    val accent = Color(0xFFF59E0B)
    val accentInk = Color(0xFF0D1014)

    // Switch orientation automatically: Portrait/Auto for Library & QR Scanner, Landscape only for Game Stream
    LaunchedEffect(view) {
        onRequestLandscape(view == ConsoleView.IN_GAME || view == ConsoleView.SPLASH_LOADING)
    }

    fun startStreamNow(handle: Long) {
        val streamFps = negotiatedFps.coerceIn(30, requestedFpsCap.coerceIn(30, 120))
        videoDecoder.setTargetFrameRate(streamFps, displayRefreshHz)
        videoDecoder.setVsyncPacingEnabled(vsyncPacerEnabled)
        VoyagerBridge.nativeStartStream(handle, negotiatedW, negotiatedH, streamFps, true)
    }

    fun connectWithTicket(uri: String) {
        val cleanUri = uri.trim()
        if (cleanUri.isEmpty()) return
        if (!nativeLoaded) {
            hostStatus = "Native Rust library not loaded on this ABI"
            return
        }
        if (sessionHandle != 0L) {
            VoyagerBridge.nativeStopSession(sessionHandle)
            sessionHandle = 0L
            onHandleChanged(0L)
        }
        hostStatus = "Connecting (LAN Direct + WAN STUN race)..."
        statusBannerNote = ""
        val cb = object : VoyagerSessionCallback {
            override fun onConnected(
                hostName: String,
                encoderBackend: String,
                path: String,
                width: Int,
                height: Int,
                fps: Int,
            ) {
                runOnUi {
                    hostStatus = "$hostName ($encoderBackend)"
                    connectionPath = path
                    negotiatedW = width
                    negotiatedH = height
                    negotiatedFps = fps
                    statusBannerNote = ""
                    onSaveTicket(cleanUri)
                    videoDecoder.setTargetFrameRate(fps, displayRefreshHz)
                }
            }

            override fun onError(message: String) {
                runOnUi {
                    hostStatus = "Error: $message"
                    connectionPath = "Offline"
                }
            }

            override fun onStatusNote(message: String) {
                runOnUi {
                    statusBannerNote = if (message == "Reconnected") "" else message
                }
            }

            override fun onLibraryJson(json: String) {
                runOnUi {
                    try {
                        val arr = JSONArray(json)
                        games.clear()
                        for (i in 0 until arr.length()) {
                            val obj = arr.getJSONObject(i)
                            games.add(
                                LibraryGameCard(
                                    id = obj.optString("id"),
                                    title = obj.optString("title"),
                                    tag = obj.optString("source", "Steam"),
                                    launchTarget = obj.optString("launch_target"),
                                ),
                            )
                        }
                    } catch (_: Throwable) {
                    }
                }
            }

            override fun onSessionStateJson(json: String) {
                runOnUi {
                    try {
                        val obj = JSONObject(json)
                        when {
                            obj.has("LaunchingSplash") -> {
                                splashStatus = obj.getJSONObject("LaunchingSplash").optString("status_text", "Launching...")
                                view = ConsoleView.SPLASH_LOADING
                            }
                            obj.has("WaitingForWindow") -> {
                                splashStatus = "Waiting for game window to render..."
                                view = ConsoleView.SPLASH_LOADING
                            }
                            obj.has("InGame") -> {
                                view = ConsoleView.IN_GAME
                                if (sessionHandle != 0L) {
                                    startStreamNow(sessionHandle)
                                }
                            }
                        }
                    } catch (_: Throwable) {
                    }
                }
            }

            override fun onVideoFrame(data: ByteArray, width: Int, height: Int, codecId: Int, isKeyframe: Boolean) {
                videoDecoder.submitFrame(data, width, height, codecId, isKeyframe)
            }

            override fun onAudioPcm(samples: ShortArray, sampleRate: Int) {
                audioPlayer.submitPcm(samples, sampleRate)
            }

            override fun onAbrUpdate(bitrateKbps: Int, fecPercentage: Int) {
                runOnUi {
                    liveBitrateKbps = bitrateKbps
                    liveFecPct = fecPercentage
                }
            }

            override fun onFpsTick(fps: Int) {
                runOnUi { liveFps = fps }
            }

            override fun onRttMs(rttMs: Int) {
                runOnUi { liveRttMs = rttMs }
            }
        }

        val handle = VoyagerBridge.nativeStartSession(
            cleanUri,
            decoderCaps.modelName,
            profileJson,
            720,
            requestedFpsCap,
            cb,
        )
        sessionHandle = handle
        onHandleChanged(handle)
        if (handle == 0L) {
            hostStatus = "Invalid voyager://v1/... pairing ticket"
        } else {
            onSaveTicket(cleanUri)
        }
    }

    // Auto-connect to previously paired PC when reopening the app
    LaunchedEffect(Unit) {
        if (initialSavedTicket.isNotBlank() && nativeLoaded) {
            connectWithTicket(initialSavedTicket)
        }
    }

    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(bg),
    ) {
        when (view) {
            ConsoleView.QR_SCANNER -> {
                QrScannerOverlay(
                    onQrScanned = { scannedUri ->
                        ticketInput = scannedUri
                        view = ConsoleView.LIBRARY
                        connectWithTicket(scannedUri)
                    },
                    onClose = { view = ConsoleView.LIBRARY },
                )
            }

            ConsoleView.LIBRARY -> {
                Column(
                    modifier = Modifier
                        .fillMaxSize()
                        .statusBarsPadding()
                        .navigationBarsPadding()
                        .padding(horizontal = 18.dp, vertical = 14.dp),
                    verticalArrangement = Arrangement.spacedBy(14.dp),
                ) {
                    // Header row
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text(
                                text = "VOYAGER GC",
                                color = Color.White,
                                fontSize = 22.sp,
                                fontWeight = FontWeight.Bold,
                                letterSpacing = 1.5.sp,
                            )
                            Text(
                                text = "$hostStatus | $connectionPath | ${panelHzInt}Hz",
                                color = Color(0xFF98A6B8),
                                fontSize = 12.sp,
                            )
                        }
                        Box(
                            modifier = Modifier
                                .background(accent, RoundedCornerShape(8.dp))
                                .clickable { view = ConsoleView.QR_SCANNER }
                                .padding(horizontal = 14.dp, vertical = 10.dp),
                        ) {
                            Text(
                                text = "Scan QR",
                                color = accentInk,
                                fontSize = 12.sp,
                                fontWeight = FontWeight.Bold,
                            )
                        }
                    }

                    // Action & mode chips (horizontally scrollable so Portrait never clips)
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .horizontalScroll(rememberScrollState()),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        MobileLaunchMode.entries.forEach { mode ->
                            val active = selectedMode == mode
                            Box(
                                modifier = Modifier
                                    .background(
                                        if (active) accent.copy(alpha = 0.18f) else surfaceColor,
                                        RoundedCornerShape(8.dp),
                                    )
                                    .border(1.dp, if (active) accent else borderColor, RoundedCornerShape(8.dp))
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
                                .background(surfaceColor, RoundedCornerShape(8.dp))
                                .border(1.dp, borderColor, RoundedCornerShape(8.dp))
                                .clickable { showPairDialog = true }
                                .padding(horizontal = 12.dp, vertical = 8.dp),
                        ) {
                            Text(text = "Paste URI", color = Color.White, fontSize = 12.sp)
                        }
                        Box(
                            modifier = Modifier
                                .background(surfaceColor, RoundedCornerShape(8.dp))
                                .border(1.dp, borderColor, RoundedCornerShape(8.dp))
                                .clickable { showAddDialog = true }
                                .padding(horizontal = 12.dp, vertical = 8.dp),
                        ) {
                            Text(text = "+ Add Game", color = Color.White, fontSize = 12.sp)
                        }
                        if (ticketInput.isNotBlank() && connectionPath == "Offline") {
                            Box(
                                modifier = Modifier
                                    .background(accent.copy(alpha = 0.18f), RoundedCornerShape(8.dp))
                                    .border(1.dp, accent, RoundedCornerShape(8.dp))
                                    .clickable { connectWithTicket(ticketInput) }
                                    .padding(horizontal = 12.dp, vertical = 8.dp),
                            ) {
                                Text(text = "Reconnect", color = accent, fontSize = 12.sp, fontWeight = FontWeight.Bold)
                            }
                        }
                    }

                    // Games list (vertical scroll, great in both Portrait & Landscape)
                    Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
                        if (games.isEmpty()) {
                            Column(
                                modifier = Modifier
                                    .align(Alignment.Center)
                                    .fillMaxWidth()
                                    .background(surfaceColor, RoundedCornerShape(12.dp))
                                    .border(1.dp, borderColor, RoundedCornerShape(12.dp))
                                    .padding(24.dp),
                                horizontalAlignment = Alignment.CenterHorizontally,
                                verticalArrangement = Arrangement.spacedBy(10.dp),
                            ) {
                                Text(
                                    text = if (sessionHandle == 0L) "No PC Host Connected" else "No Games Found on Host",
                                    color = Color.White,
                                    fontSize = 18.sp,
                                    fontWeight = FontWeight.SemiBold,
                                )
                                Text(
                                    text = if (sessionHandle == 0L) {
                                        "Open Voyager GC on your PC and tap Scan QR to pair."
                                    } else {
                                        "Add Steam games or tap + Add Game to register a Windows executable."
                                    },
                                    color = Color(0xFF98A6B8),
                                    fontSize = 13.sp,
                                )
                                if (sessionHandle == 0L) {
                                    Button(
                                        onClick = { view = ConsoleView.QR_SCANNER },
                                        colors = ButtonDefaults.buttonColors(
                                            containerColor = accent,
                                            contentColor = accentInk,
                                        ),
                                    ) {
                                        Text("Scan PC QR Code", fontWeight = FontWeight.Bold)
                                    }
                                }
                            }
                        } else {
                            LazyColumn(
                                verticalArrangement = Arrangement.spacedBy(12.dp),
                                modifier = Modifier.fillMaxSize(),
                            ) {
                                items(games) { game ->
                                    Row(
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .background(surfaceColor, RoundedCornerShape(12.dp))
                                            .border(1.dp, borderColor, RoundedCornerShape(12.dp))
                                            .clickable {
                                                activeGame = game
                                                splashStatus = "Starting ${game.title} (${selectedMode.label})..."
                                                view = ConsoleView.SPLASH_LOADING
                                                if (nativeLoaded && sessionHandle != 0L) {
                                                    VoyagerBridge.nativeLaunchGame(sessionHandle, game.id, selectedMode.code)
                                                }
                                            }
                                            .padding(16.dp),
                                        horizontalArrangement = Arrangement.SpaceBetween,
                                        verticalAlignment = Alignment.CenterVertically,
                                    ) {
                                        Column(modifier = Modifier.weight(1f)) {
                                            Text(game.tag, color = accent, fontSize = 11.sp, fontWeight = FontWeight.SemiBold)
                                            Spacer(modifier = Modifier.height(2.dp))
                                            Text(
                                                game.title,
                                                color = Color.White,
                                                fontSize = 17.sp,
                                                fontWeight = FontWeight.SemiBold,
                                            )
                                        }
                                        Text("Play", color = accent, fontSize = 13.sp, fontWeight = FontWeight.Bold)
                                    }
                                }
                            }
                        }
                    }

                    // Bottom bar: FPS target, Frame Pacer, and Direct Live Stream
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .horizontalScroll(rememberScrollState()),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        val fpsOptions = listOf(panelHzInt, 60, 30).distinct()
                        fpsOptions.forEach { cap ->
                            val active = requestedFpsCap == cap
                            Box(
                                modifier = Modifier
                                    .background(
                                        if (active) accent.copy(alpha = 0.18f) else surfaceColor,
                                        RoundedCornerShape(6.dp),
                                    )
                                    .border(1.dp, if (active) accent else borderColor, RoundedCornerShape(6.dp))
                                    .clickable { requestedFpsCap = cap }
                                    .padding(horizontal = 9.dp, vertical = 7.dp),
                            ) {
                                Text(
                                    text = if (cap == panelHzInt) "Auto ${cap}Hz" else "${cap} FPS",
                                    color = if (active) accent else Color(0xFF98A6B8),
                                    fontSize = 11.sp,
                                )
                            }
                        }
                        Box(
                            modifier = Modifier
                                .background(
                                    if (vsyncPacerEnabled) accent.copy(alpha = 0.18f) else surfaceColor,
                                    RoundedCornerShape(6.dp),
                                )
                                .border(
                                    1.dp,
                                    if (vsyncPacerEnabled) accent else borderColor,
                                    RoundedCornerShape(6.dp),
                                )
                                .clickable {
                                    vsyncPacerEnabled = !vsyncPacerEnabled
                                    videoDecoder.setVsyncPacingEnabled(vsyncPacerEnabled)
                                }
                                .padding(horizontal = 9.dp, vertical = 7.dp),
                        ) {
                            Text(
                                text = if (vsyncPacerEnabled) "Pacer: VSync Hz" else "Pacer: Raw",
                                color = if (vsyncPacerEnabled) accent else Color(0xFF98A6B8),
                                fontSize = 11.sp,
                            )
                        }
                        if (sessionHandle != 0L && connectionPath != "Offline") {
                            Box(
                                modifier = Modifier
                                    .background(accent, RoundedCornerShape(6.dp))
                                    .clickable {
                                        view = ConsoleView.IN_GAME
                                        startStreamNow(sessionHandle)
                                    }
                                    .padding(horizontal = 12.dp, vertical = 7.dp),
                            ) {
                                Text(
                                    text = "Desktop Stream (${negotiatedFps}Hz)",
                                    color = accentInk,
                                    fontSize = 11.sp,
                                    fontWeight = FontWeight.Bold,
                                )
                            }
                        }
                    }
                }
            }

            ConsoleView.SPLASH_LOADING -> {
                Column(
                    modifier = Modifier
                        .fillMaxSize()
                        .padding(24.dp),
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
                        text = splashStatus,
                        color = Color(0xFF98A6B8),
                        fontSize = 14.sp,
                    )
                    Spacer(modifier = Modifier.height(20.dp))
                    Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        Button(
                            onClick = {
                                view = ConsoleView.IN_GAME
                                if (nativeLoaded && sessionHandle != 0L) {
                                    startStreamNow(sessionHandle)
                                }
                            },
                            colors = ButtonDefaults.buttonColors(
                                containerColor = accent,
                                contentColor = accentInk,
                            ),
                        ) {
                            Text("Open Stream Surface", fontWeight = FontWeight.Bold)
                        }
                        OutlinedButton(onClick = { view = ConsoleView.LIBRARY }) {
                            Text("Back to Library")
                        }
                    }
                }
            }

            ConsoleView.IN_GAME -> {
                Box(modifier = Modifier.fillMaxSize()) {
                    AndroidView(
                        modifier = Modifier.fillMaxSize(),
                        factory = { ctx ->
                            SurfaceView(ctx).apply {
                                holder.addCallback(object : SurfaceHolder.Callback {
                                    override fun surfaceCreated(h: SurfaceHolder) {
                                        videoDecoder.attachSurface(h.surface)
                                    }

                                    override fun surfaceChanged(h: SurfaceHolder, f: Int, w: Int, ht: Int) {
                                        videoDecoder.attachSurface(h.surface)
                                    }

                                    override fun surfaceDestroyed(h: SurfaceHolder) {
                                        videoDecoder.attachSurface(null)
                                    }
                                })
                            }
                        },
                    )

                    if (showTouchGamepad) {
                        VirtualGamepadOverlay(
                            modifier = Modifier.fillMaxSize(),
                            onGamepadState = onSendGamepad,
                        )
                    }

                    val pacerLabel = if (vsyncPacerEnabled) "VSync ${negotiatedFps}Hz" else "Raw"
                    val notePart = if (statusBannerNote.isNotBlank()) " | $statusBannerNote" else ""
                    Text(
                        text = "${activeGame?.title ?: "Stream"} | $connectionPath | ${liveFps}/${negotiatedFps}fps ($pacerLabel) | ${liveRttMs}ms | ${liveBitrateKbps} kbps | FEC $liveFecPct%$notePart",
                        color = Color.White,
                        fontSize = 11.sp,
                        modifier = Modifier
                            .align(Alignment.TopStart)
                            .padding(10.dp)
                            .background(Color(0xCC0D1014), RoundedCornerShape(6.dp))
                            .padding(horizontal = 10.dp, vertical = 6.dp),
                    )

                    Row(
                        modifier = Modifier
                            .align(Alignment.TopEnd)
                            .padding(10.dp),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Box(
                            modifier = Modifier
                                .background(Color(0xCC0D1014), RoundedCornerShape(6.dp))
                                .border(1.dp, if (vsyncPacerEnabled) accent else borderColor, RoundedCornerShape(6.dp))
                                .clickable {
                                    vsyncPacerEnabled = !vsyncPacerEnabled
                                    videoDecoder.setVsyncPacingEnabled(vsyncPacerEnabled)
                                }
                                .padding(horizontal = 10.dp, vertical = 6.dp),
                        ) {
                            Text(
                                text = if (vsyncPacerEnabled) "Pacer: VSync" else "Pacer: Raw",
                                color = if (vsyncPacerEnabled) accent else Color.White,
                                fontSize = 11.sp,
                            )
                        }
                        Box(
                            modifier = Modifier
                                .background(Color(0xCC0D1014), RoundedCornerShape(6.dp))
                                .border(1.dp, if (showTouchGamepad) accent else borderColor, RoundedCornerShape(6.dp))
                                .clickable { showTouchGamepad = !showTouchGamepad }
                                .padding(horizontal = 10.dp, vertical = 6.dp),
                        ) {
                            Text(
                                text = if (showTouchGamepad) "Touch: ON" else "Touch: OFF",
                                color = if (showTouchGamepad) accent else Color.White,
                                fontSize = 11.sp,
                            )
                        }
                        Box(
                            modifier = Modifier
                                .background(Color(0xCC991B1B), RoundedCornerShape(6.dp))
                                .border(1.dp, Color(0xFFEF4444), RoundedCornerShape(6.dp))
                                .clickable {
                                    if (nativeLoaded && sessionHandle != 0L) {
                                        VoyagerBridge.nativeStopStream(sessionHandle)
                                    }
                                    videoDecoder.stopCodec()
                                    view = ConsoleView.LIBRARY
                                }
                                .padding(horizontal = 10.dp, vertical = 6.dp),
                        ) {
                            Text(text = "Exit", color = Color.White, fontSize = 11.sp, fontWeight = FontWeight.Bold)
                        }
                    }
                }
            }
        }

        if (showPairDialog) {
            AlertDialog(
                onDismissRequest = { showPairDialog = false },
                title = { Text("Pair with Voyager GC Host") },
                text = {
                    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                        OutlinedTextField(
                            value = ticketInput,
                            onValueChange = { ticketInput = it },
                            label = { Text("Paste voyager://v1/... ticket URI") },
                            maxLines = 4,
                        )
                        OutlinedButton(
                            onClick = {
                                showPairDialog = false
                                view = ConsoleView.QR_SCANNER
                            },
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Text("Or Scan QR Code with Camera")
                        }
                        if (ticketInput.isNotBlank()) {
                            TextButton(
                                onClick = {
                                    ticketInput = ""
                                    onClearSavedTicket()
                                    if (sessionHandle != 0L) {
                                        VoyagerBridge.nativeStopSession(sessionHandle)
                                        sessionHandle = 0L
                                        onHandleChanged(0L)
                                    }
                                    hostStatus = "Not paired (Tap Scan QR)"
                                    connectionPath = "Offline"
                                    games.clear()
                                    showPairDialog = false
                                },
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                Text("Forget Saved PC", color = Color(0xFFEF4444))
                            }
                        }
                    }
                },
                confirmButton = {
                    Button(onClick = {
                        if (ticketInput.isNotBlank()) {
                            connectWithTicket(ticketInput)
                            showPairDialog = false
                        }
                    }) {
                        Text("Connect")
                    }
                },
                dismissButton = {
                    TextButton(onClick = { showPairDialog = false }) {
                        Text("Cancel")
                    }
                },
            )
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
                            val t = newGameTitle.trim()
                            val p = newGameExe.trim()
                            if (nativeLoaded && sessionHandle != 0L) {
                                VoyagerBridge.nativeAddManualGame(sessionHandle, t, p)
                            } else {
                                games.add(LibraryGameCard("manual-${games.size}", t, "Manual", p))
                            }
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
