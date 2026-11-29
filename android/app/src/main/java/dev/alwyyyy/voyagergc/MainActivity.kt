package dev.alwyyyy.voyagergc

import androidx.compose.ui.graphics.asImageBitmap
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
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import org.json.JSONArray
import org.json.JSONObject
import kotlin.math.roundToInt

private enum class ConsoleView { MAIN, GAME_DETAIL, SPLASH_LOADING, IN_GAME, QR_SCANNER }

private enum class MainTab(val label: String) {
    HOME("Home"),
    DESKTOP("Desktop"),
    SETTINGS("Settings"),
}

private enum class MobileLaunchMode(val code: Int, val label: String) {
    PRIVATE_MONITOR_OFF(0, "Private (Monitor Off)"),
    GHOST_BACKGROUND(1, "Ghost (2nd Screen)"),
    DESKTOP(2, "Desktop"),
}

private data class LibraryGameCard(
    val id: String,
    val title: String,
    val tag: String,
    val launchTarget: String,
    val appId: String = "",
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

    private fun applyImmersiveCutoutMode() {
        WindowCompat.setDecorFitsSystemWindows(window, false)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            window.attributes = window.attributes.apply {
                layoutInDisplayCutoutMode =
                    WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
            }
        } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            window.attributes = window.attributes.apply {
                layoutInDisplayCutoutMode =
                    WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
            }
        }
        WindowInsetsControllerCompat(window, window.decorView).apply {
            systemBarsBehavior =
                WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            hide(WindowInsetsCompat.Type.systemBars())
        }
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus) {
            applyImmersiveCutoutMode()
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        applyImmersiveCutoutMode()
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
            VoyagerCloudApp(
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
private fun VoyagerCloudApp(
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
    var view by remember { mutableStateOf(ConsoleView.MAIN) }
    var activeTab by remember { mutableStateOf(MainTab.HOME) }
    var selectedMode by remember { mutableStateOf(MobileLaunchMode.PRIVATE_MONITOR_OFF) }
    var requestedFpsCap by remember { mutableIntStateOf(panelHzInt.coerceIn(30, 120)) }
    var requestedResHeight by remember { mutableIntStateOf(720) }
    var customW by remember { mutableStateOf("1920") }
    var customH by remember { mutableStateOf("1080") }
    var phoneDisplay by remember { mutableStateOf(false) }
    var videoAspect by remember { mutableFloatStateOf(16f / 9f) }
    val ctx = androidx.compose.ui.platform.LocalContext.current
    var vsyncPacerEnabled by remember { mutableStateOf(false) }
    var showTouchGamepad by remember { mutableStateOf(!hasPhysicalGamepad) }
    var showStatsHud by remember { mutableStateOf(true) }

    val localArt = remember { mutableStateMapOf<String, android.graphics.Bitmap>() }
    var activeGame by remember { mutableStateOf<LibraryGameCard?>(null) }
    var searchQuery by remember { mutableStateOf("") }
    var showAddDialog by remember { mutableStateOf(false) }
    var showPairDialog by remember { mutableStateOf(false) }
    var ticketInput by remember { mutableStateOf(initialSavedTicket) }
    var newGameTitle by remember { mutableStateOf("") }
    var newGameExe by remember { mutableStateOf("") }

    var sessionHandle by remember { mutableLongStateOf(0L) }
    var hostName by remember { mutableStateOf("") }
    var hostStatus by remember {
        mutableStateOf(
            if (initialSavedTicket.isNotBlank()) "Connecting to PC..." else "Not Paired",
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
    var splashStatus by remember { mutableStateOf("Starting game on PC...") }

    val games = remember { mutableStateListOf<LibraryGameCard>() }

    // Clean Dark + Blue + White console palette
    val bg = Color(0xFF081416)
    val surface = Color(0xFF102327)
    val surfaceElevated = Color(0xFF193438)
    val border = Color(0xFF26334D)
    val accent = Color(0xFF5CE0C5)
    val accentInk = Color(0xFF082322)
    val greenOk = Color(0xFF60A5FA)
    val muted = Color(0xFF94A3B8)

    LaunchedEffect(view) {
        onRequestLandscape(view == ConsoleView.IN_GAME || view == ConsoleView.SPLASH_LOADING)
    }

    @Suppress("DEPRECATION")
    fun phoneSize(): Pair<Int,Int> {
        val activity=ctx as android.app.Activity
        val display=if(Build.VERSION.SDK_INT >= 30) activity.display ?: activity.windowManager.defaultDisplay else activity.windowManager.defaultDisplay
        val mode=display.mode
        return (maxOf(mode.physicalWidth,mode.physicalHeight).coerceIn(320,3840) and -2) to
            (minOf(mode.physicalWidth,mode.physicalHeight).coerceIn(180,2160) and -2)
    }
    fun startStreamNow(handle: Long) {
        val streamFps = requestedFpsCap.coerceIn(30, 120)
        val (streamW, streamH) = if (phoneDisplay) {
            phoneSize()
        } else if (requestedResHeight == -1) {
            customW.toInt() to customH.toInt()
        } else if (requestedResHeight == 0) {
            negotiatedW to negotiatedH
        } else {
            val h = (requestedResHeight and 1.inv()).coerceIn(360, 1080)
            val aspectW = ((h.toLong() * negotiatedW.coerceAtLeast(1)) / negotiatedH.coerceAtLeast(1))
                .toInt()
                .coerceIn(480, 1920) and 1.inv()
            aspectW to h
        }
        videoDecoder.setTargetFrameRate(streamFps, displayRefreshHz)
        videoDecoder.setVsyncPacingEnabled(vsyncPacerEnabled)
        VoyagerBridge.nativeStartStream(handle, streamW, streamH, streamFps, true, phoneDisplay)
    }

    var launchId by remember { mutableStateOf<String?>(null) }
    fun closeGame() {
        launchId = null
        if (nativeLoaded && sessionHandle != 0L) VoyagerBridge.nativeStopStream(sessionHandle)
        videoDecoder.stopCodec()
        view = ConsoleView.MAIN
    }
    androidx.activity.compose.BackHandler(enabled = view == ConsoleView.IN_GAME || view == ConsoleView.SPLASH_LOADING) { closeGame() }

    fun launchSelectedGame(game: LibraryGameCard) {
        launchId = game.id
        activeGame = game
        splashStatus = "Launching ${game.title}..."
        view = ConsoleView.SPLASH_LOADING
        if (nativeLoaded && sessionHandle != 0L) {
            val (width,height) = if(phoneDisplay) phoneSize() else 0 to 0
            VoyagerBridge.nativeLaunchGame(sessionHandle, game.id, selectedMode.code,width,height)
        }
    }

    fun connectWithTicket(uri: String) {
        val cleanUri = uri.trim()
        if (cleanUri.isEmpty()) return
        if (!nativeLoaded) {
            hostStatus = "Native Rust engine missing"
            return
        }
        if (sessionHandle != 0L) {
            VoyagerBridge.nativeStopSession(sessionHandle)
            sessionHandle = 0L
            onHandleChanged(0L)
        }
        hostStatus = "Auto-connecting (LAN + WAN)..."
        statusBannerNote = ""
        val cb = object : VoyagerSessionCallback {
            override fun onConnected(
                host: String,
                encoderBackend: String,
                path: String,
                width: Int,
                height: Int,
                fps: Int,
            ) {
                runOnUi {
                    hostName = host
                    hostStatus = "$host • $path"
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
                    hostStatus = message
                    connectionPath = "Offline"
                }
            }

            override fun onStatusNote(message: String) {
                runOnUi {
                    statusBannerNote = if (message == "Reconnected") "" else message
                    if (connectionPath == "Offline" && message.isNotBlank()) {
                        hostStatus = message
                    }
                }
            }

            override fun onArtworkJson(json: String) {
                val obj=JSONObject(json)
                val bytes=android.util.Base64.decode(obj.getString("jpeg"),android.util.Base64.DEFAULT)
                android.graphics.BitmapFactory.decodeByteArray(bytes,0,bytes.size)?.let { bmp ->
                    runOnUi { localArt[obj.getString("id")]=bmp }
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
                                    appId = obj.optString("app_id"),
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
                        if (json == "\"Stopped\"") {
                            launchId = null
                            view = ConsoleView.MAIN
                            return@runOnUi
                        }
                        val obj = JSONObject(json)
                        val event = listOf("LaunchingSplash", "WaitingForWindow", "InGame").firstOrNull { obj.has(it) }
                        if(event == null || obj.getJSONObject(event).optString("game_id") != launchId) return@runOnUi
                        when {
                            obj.has("LaunchingSplash") -> {
                                splashStatus = obj.getJSONObject("LaunchingSplash").optString("status_text", "Launching...")
                                view = ConsoleView.SPLASH_LOADING
                            }
                            obj.has("WaitingForWindow") -> {
                                splashStatus = "Waiting for game window..."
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

            override fun onVideoFrame(data: ByteArray, width: Int, height: Int, codecId: Int, isKeyframe: Boolean): Boolean {
                val aspect = width.toFloat() / height.coerceAtLeast(1)
                if (aspect != videoAspect) runOnUi { videoAspect = aspect }
                return videoDecoder.submitFrame(data, width, height, codecId, isKeyframe)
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
            hostStatus = "Invalid pairing ticket"
        } else {
            onSaveTicket(cleanUri)
        }
    }

    // Always auto-connect silently on startup using the saved ticket (LAN or WAN)
    LaunchedEffect(Unit) {
        if (initialSavedTicket.isNotBlank() && nativeLoaded) {
            connectWithTicket(initialSavedTicket)
        }
    }

    val isOnline = connectionPath != "Offline"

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
                        view = ConsoleView.MAIN
                        activeTab = MainTab.HOME
                        connectWithTicket(scannedUri)
                    },
                    onClose = { view = ConsoleView.MAIN },
                )
            }

            ConsoleView.MAIN -> {
                Column(
                    modifier = Modifier
                        .fillMaxSize()
                        .statusBarsPadding()
                        .navigationBarsPadding(),
                ) {
                    // Clean Xbox Cloud-inspired top header bar (no profile/avatar clutter)
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .background(surface)
                            .padding(horizontal = 18.dp, vertical = 14.dp),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text(
                                text = "VOYAGER GC",
                                color = Color.White,
                                fontSize = 19.sp,
                                fontWeight = FontWeight.ExtraBold,
                                letterSpacing = 1.6.sp,
                            )
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                Box(
                                    modifier = Modifier
                                        .size(8.dp)
                                        .clip(CircleShape)
                                        .background(if (isOnline) greenOk else accent),
                                )
                                Text(
                                    text = hostStatus,
                                    color = if (isOnline) Color(0xFFD1FAE5) else muted,
                                    fontSize = 12.sp,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                        }

                        if (!isOnline && ticketInput.isBlank()) {
                            Box(
                                modifier = Modifier
                                    .background(accent, RoundedCornerShape(8.dp))
                                    .clickable { view = ConsoleView.QR_SCANNER }
                                    .padding(horizontal = 14.dp, vertical = 8.dp),
                            ) {
                                Text("Scan QR", color = accentInk, fontSize = 12.sp, fontWeight = FontWeight.Bold)
                            }
                        } else if (isOnline) {
                            Box(
                                modifier = Modifier
                                    .background(surfaceElevated, RoundedCornerShape(8.dp))
                                    .border(1.dp, border, RoundedCornerShape(8.dp))
                                    .padding(horizontal = 10.dp, vertical = 6.dp),
                            ) {
                                Text(
                                    text = "${negotiatedFps}Hz",
                                    color = accent,
                                    fontSize = 12.sp,
                                    fontWeight = FontWeight.Bold,
                                )
                            }
                        }
                    }

                    // Main tab content
                    Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
                        when (activeTab) {
                            MainTab.HOME -> {
                                if (ticketInput.isBlank() && games.isEmpty()) {
                                    // First-run pairing screen
                                    Column(
                                        modifier = Modifier
                                            .align(Alignment.Center)
                                            .padding(24.dp)
                                            .fillMaxWidth()
                                            .background(surface, RoundedCornerShape(16.dp))
                                            .border(1.dp, border, RoundedCornerShape(16.dp))
                                            .padding(24.dp),
                                        horizontalAlignment = Alignment.CenterHorizontally,
                                        verticalArrangement = Arrangement.spacedBy(12.dp),
                                    ) {
                                        Text(
                                            text = "Connect Your PC",
                                            color = Color.White,
                                            fontSize = 22.sp,
                                            fontWeight = FontWeight.Bold,
                                        )
                                        Text(
                                            text = "Open Voyager GC on your Windows PC and scan the QR code once. After that, your phone auto-connects over Wi-Fi or mobile internet.",
                                            color = muted,
                                            fontSize = 13.sp,
                                        )
                                        Spacer(modifier = Modifier.height(4.dp))
                                        Button(
                                            onClick = { view = ConsoleView.QR_SCANNER },
                                            modifier = Modifier.fillMaxWidth().height(48.dp),
                                            colors = ButtonDefaults.buttonColors(
                                                containerColor = accent,
                                                contentColor = accentInk,
                                            ),
                                            shape = RoundedCornerShape(10.dp),
                                        ) {
                                            Text("Scan PC QR Code", fontSize = 15.sp, fontWeight = FontWeight.Bold)
                                        }
                                        OutlinedButton(
                                            onClick = { showPairDialog = true },
                                            modifier = Modifier.fillMaxWidth().height(44.dp),
                                            shape = RoundedCornerShape(10.dp),
                                        ) {
                                            Text("Paste Ticket URI", color = Color.White)
                                        }
                                    }
                                } else {
                                    val filteredGames = games.filter {
                                        searchQuery.isBlank() || it.title.contains(searchQuery.trim(), ignoreCase = true)
                                    }
                                    val featured = filteredGames.firstOrNull()

                                    LazyVerticalGrid(
                                        columns = GridCells.Fixed(2),
                                        contentPadding = PaddingValues(16.dp),
                                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                                        verticalArrangement = Arrangement.spacedBy(12.dp),
                                        modifier = Modifier.fillMaxSize(),
                                    ) {
                                        // Featured Hero Card (Xbox Cloud style)
                                        if (featured != null) {
                                            item(span = { GridItemSpan(2) }) {
                                                Box(
                                                    modifier = Modifier
                                                        .fillMaxWidth()
                                                        .height(175.dp)
                                                        .clip(RoundedCornerShape(16.dp))
                                                        .background(
                                                            Brush.linearGradient(
                                                                listOf(Color(0xFF1E3A8A), Color(0xFF141E33), Color(0xFF081416)),
                                                            ),
                                                        )
                                                        .border(1.dp, accent.copy(alpha = 0.45f), RoundedCornerShape(16.dp))
                                                        .clickable {
                                                            activeGame = featured
                                                            view = ConsoleView.GAME_DETAIL
                                                        }
                                                        .padding(20.dp),
                                                ) {
                                                    GameCover(featured.appId,localArt[featured.id],Modifier.matchParentSize())
                                                    Column(
                                                        modifier = Modifier.align(Alignment.BottomStart).background(Color.Black.copy(alpha=.72f)).padding(10.dp),
                                                        verticalArrangement = Arrangement.spacedBy(8.dp),
                                                    ) {
                                                        Text(
                                                            text = "READY TO PLAY • ${featured.tag.uppercase()}",
                                                            color = accent,
                                                            fontSize = 11.sp,
                                                            fontWeight = FontWeight.Bold,
                                                            letterSpacing = 1.sp,
                                                        )
                                                        Text(
                                                            text = featured.title,
                                                            color = Color.White,
                                                            fontSize = 24.sp,
                                                            fontWeight = FontWeight.ExtraBold,
                                                            maxLines = 2,
                                                            overflow = TextOverflow.Ellipsis,
                                                        )
                                                        Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                                                            Box(
                                                                modifier = Modifier
                                                                    .background(accent, RoundedCornerShape(8.dp))
                                                                    .clickable { launchSelectedGame(featured) }
                                                                    .padding(horizontal = 18.dp, vertical = 9.dp),
                                                            ) {
                                                                Text("Play Now", color = accentInk, fontSize = 13.sp, fontWeight = FontWeight.Bold)
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }

                                        // Search bar
                                        item(span = { GridItemSpan(2) }) {
                                            OutlinedTextField(
                                                value = searchQuery,
                                                onValueChange = { searchQuery = it },
                                                placeholder = { Text("Search your PC games...", color = muted, fontSize = 14.sp) },
                                                singleLine = true,
                                                modifier = Modifier.fillMaxWidth(),
                                                shape = RoundedCornerShape(10.dp),
                                            )
                                        }

                                        // Section header
                                        item(span = { GridItemSpan(2) }) {
                                            Row(
                                                modifier = Modifier.fillMaxWidth().padding(top = 4.dp),
                                                horizontalArrangement = Arrangement.SpaceBetween,
                                                verticalAlignment = Alignment.CenterVertically,
                                            ) {
                                                Text(
                                                    text = if (isOnline) "YOUR PC LIBRARY (${filteredGames.size})" else "CONNECTING TO PC...",
                                                    color = muted,
                                                    fontSize = 12.sp,
                                                    fontWeight = FontWeight.Bold,
                                                    letterSpacing = 0.8.sp,
                                                )
                                                Text(
                                                    text = "+ Add Game",
                                                    color = accent,
                                                    fontSize = 12.sp,
                                                    fontWeight = FontWeight.Bold,
                                                    modifier = Modifier.clickable { showAddDialog = true },
                                                )
                                            }
                                        }

                                        if (filteredGames.isEmpty()) {
                                            item(span = { GridItemSpan(2) }) {
                                                Column(
                                                    modifier = Modifier
                                                        .fillMaxWidth()
                                                        .background(surface, RoundedCornerShape(12.dp))
                                                        .border(1.dp, border, RoundedCornerShape(12.dp))
                                                        .padding(20.dp),
                                                    verticalArrangement = Arrangement.spacedBy(6.dp),
                                                ) {
                                                    Text(
                                                        text = if (isOnline) "No games found" else "Searching for your PC...",
                                                        color = Color.White,
                                                        fontSize = 16.sp,
                                                        fontWeight = FontWeight.SemiBold,
                                                    )
                                                    Text(
                                                        text = if (isOnline) {
                                                            "Tap + Add Game or open Voyager GC on PC to rescan Steam."
                                                        } else {
                                                            "Make sure Voyager GC is running on your PC. Auto-reconnect runs continuously over Wi-Fi and mobile data."
                                                        },
                                                        color = muted,
                                                        fontSize = 13.sp,
                                                    )
                                                }
                                            }
                                        } else {
                                            items(filteredGames) { game ->
                                                val initials = game.title
                                                    .split(" ")
                                                    .filter { it.isNotBlank() }
                                                    .take(2)
                                                    .joinToString("") { it.first().uppercase() }
                                                    .ifEmpty { "VG" }

                                                Column(
                                                    modifier = Modifier
                                                        .fillMaxWidth()
                                                        .aspectRatio(0.84f)
                                                        .clip(RoundedCornerShape(14.dp))
                                                        .background(surface)
                                                        .border(1.dp, border, RoundedCornerShape(14.dp))
                                                        .clickable {
                                                            activeGame = game
                                                            view = ConsoleView.GAME_DETAIL
                                                        },
                                                ) {
                                                    Box(
                                                        modifier = Modifier
                                                            .fillMaxWidth()
                                                            .weight(1f)
                                                            .background(
                                                                Brush.verticalGradient(
                                                                    listOf(surfaceElevated, Color(0xFF10151E)),
                                                                ),
                                                            ),
                                                        contentAlignment = Alignment.Center,
                                                    ) {
                                                        Text(
                                                            text = initials,
                                                            color = accent.copy(alpha = 0.85f),
                                                            fontSize = 30.sp,
                                                            fontWeight = FontWeight.ExtraBold,
                                                        )
                                                        GameCover(game.appId, localArt[game.id], Modifier.fillMaxSize())
                                                    }
                                                    Column(modifier = Modifier.padding(12.dp)) {
                                                        Text(
                                                            text = game.tag,
                                                            color = accent,
                                                            fontSize = 10.sp,
                                                            fontWeight = FontWeight.Bold,
                                                        )
                                                        Spacer(modifier = Modifier.height(2.dp))
                                                        Text(
                                                            text = game.title,
                                                            color = Color.White,
                                                            fontSize = 14.sp,
                                                            fontWeight = FontWeight.Bold,
                                                            maxLines = 2,
                                                            overflow = TextOverflow.Ellipsis,
                                                        )
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }

                            MainTab.DESKTOP -> {
                                Column(
                                    modifier = Modifier
                                        .fillMaxSize()
                                        .padding(20.dp),
                                    verticalArrangement = Arrangement.Center,
                                    horizontalAlignment = Alignment.CenterHorizontally,
                                ) {
                                    Column(
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .background(surface, RoundedCornerShape(16.dp))
                                            .border(1.dp, border, RoundedCornerShape(16.dp))
                                            .padding(22.dp),
                                        verticalArrangement = Arrangement.spacedBy(12.dp),
                                    ) {
                                        Text("Remote Desktop Stream", color = Color.White, fontSize = 20.sp, fontWeight = FontWeight.Bold)
                                        Text(
                                            text = if (isOnline) {
                                                "Connected to ${hostName.ifBlank { "PC" }} ($connectionPath) at ${negotiatedW}x${negotiatedH} @ ${negotiatedFps}Hz."
                                            } else {
                                                "Waiting for PC connection. Once online, tap below to stream your PC screen directly."
                                            },
                                            color = muted,
                                            fontSize = 13.sp,
                                        )
                                        Button(
                                            enabled = isOnline && sessionHandle != 0L,
                                            onClick = {
                                                activeGame = null
                                                view = ConsoleView.IN_GAME
                                                startStreamNow(sessionHandle)
                                            },
                                            modifier = Modifier.fillMaxWidth().height(48.dp),
                                            colors = ButtonDefaults.buttonColors(
                                                containerColor = accent,
                                                contentColor = accentInk,
                                            ),
                                            shape = RoundedCornerShape(10.dp),
                                        ) {
                                            Text("Start Desktop Stream", fontSize = 15.sp, fontWeight = FontWeight.Bold)
                                        }
                                    }
                                }
                            }

                            MainTab.SETTINGS -> {
                                Column(
                                    modifier = Modifier
                                        .fillMaxSize()
                                        .verticalScroll(rememberScrollState())
                                        .padding(16.dp),
                                    verticalArrangement = Arrangement.spacedBy(14.dp),
                                ) {
                                    // Stream Quality & Frame Pacer
                                    Column(
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .background(surface, RoundedCornerShape(14.dp))
                                            .border(1.dp, border, RoundedCornerShape(14.dp))
                                            .padding(16.dp),
                                        verticalArrangement = Arrangement.spacedBy(12.dp),
                                    ) {
                                        Text("Display & Frame Pacer", color = Color.White, fontSize = 16.sp, fontWeight = FontWeight.Bold)
                                        Text("Phone Panel: ${panelHzInt}Hz", color = muted, fontSize = 12.sp)

                                        Text("Target FPS (Share Screen)", color = muted, fontSize = 12.sp)
                                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                            listOf(30, 45, 60, 90, 120).forEach { cap ->
                                                val active = requestedFpsCap == cap
                                                Box(
                                                    modifier = Modifier
                                                        .background(
                                                            if (active) accent.copy(alpha = 0.2f) else surfaceElevated,
                                                            RoundedCornerShape(8.dp),
                                                        )
                                                        .border(1.dp, if (active) accent else border, RoundedCornerShape(8.dp))
                                                        .clickable { requestedFpsCap = cap }
                                                        .padding(horizontal = 11.dp, vertical = 8.dp),
                                                ) {
                                                    Text(
                                                        text = "$cap",
                                                        color = if (active) accent else Color.White,
                                                        fontSize = 12.sp,
                                                    )
                                                }
                                            }
                                        }

                                        Text("Stream resolution", color = muted, fontSize = 12.sp)
                                        Row(verticalAlignment = Alignment.CenterVertically) {
                                            Switch(checked = phoneDisplay, onCheckedChange = { phoneDisplay = it })
                                            Text(" Match phone display", color = Color.White)
                                        }
                                        if (!phoneDisplay) {
                                            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                                OutlinedTextField(customW, {customW=it; if(requestedResHeight==-1) requestedResHeight=0}, label={Text("Width")}, singleLine=true, modifier=Modifier.weight(1f))
                                                OutlinedTextField(customH, {customH=it; if(requestedResHeight==-1) requestedResHeight=0}, label={Text("Height")}, singleLine=true, modifier=Modifier.weight(1f))
                                            }
                                            val w = customW.toIntOrNull()
                                            val h = customH.toIntOrNull()
                                            TextButton(onClick={requestedResHeight=-1}, enabled=w!=null && h!=null && w in 320..3840 && h in 180..2160 && w%2==0 && h%2==0) {
                                                Text(if(requestedResHeight==-1) "Custom size selected" else "Apply custom size")
                                            }
                                        }
                                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                            listOf(0 to "Auto", 720 to "720p", 1080 to "1080p").forEach { (resH, label) ->
                                                val active = requestedResHeight == resH
                                                Box(
                                                    modifier = Modifier
                                                        .background(
                                                            if (active) accent.copy(alpha = 0.2f) else surfaceElevated,
                                                            RoundedCornerShape(8.dp),
                                                        )
                                                        .border(1.dp, if (active) accent else border, RoundedCornerShape(8.dp))
                                                        .clickable { requestedResHeight = resH }
                                                        .padding(horizontal = 10.dp, vertical = 8.dp),
                                                ) {
                                                    Text(
                                                        text = label,
                                                        color = if (active) accent else Color.White,
                                                        fontSize = 12.sp,
                                                    )
                                                }
                                            }
                                        }

                                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                            Box(
                                                modifier = Modifier
                                                    .weight(1f)
                                                    .background(
                                                        if (vsyncPacerEnabled) accent.copy(alpha = 0.2f) else surfaceElevated,
                                                        RoundedCornerShape(8.dp),
                                                    )
                                                    .border(1.dp, if (vsyncPacerEnabled) accent else border, RoundedCornerShape(8.dp))
                                                    .clickable {
                                                        vsyncPacerEnabled = true
                                                        videoDecoder.setVsyncPacingEnabled(true)
                                                    }
                                                    .padding(10.dp),
                                                contentAlignment = Alignment.Center,
                                            ) {
                                                Text("VSync Auto-Hz", color = if (vsyncPacerEnabled) accent else Color.White, fontSize = 12.sp)
                                            }
                                            Box(
                                                modifier = Modifier
                                                    .weight(1f)
                                                    .background(
                                                        if (!vsyncPacerEnabled) accent.copy(alpha = 0.2f) else surfaceElevated,
                                                        RoundedCornerShape(8.dp),
                                                    )
                                                    .border(1.dp, if (!vsyncPacerEnabled) accent else border, RoundedCornerShape(8.dp))
                                                    .clickable {
                                                        vsyncPacerEnabled = false
                                                        videoDecoder.setVsyncPacingEnabled(false)
                                                    }
                                                    .padding(10.dp),
                                                contentAlignment = Alignment.Center,
                                            ) {
                                                Text("Raw Min Lag", color = if (!vsyncPacerEnabled) accent else Color.White, fontSize = 12.sp)
                                            }
                                        }

                                        Row(
                                            modifier = Modifier.fillMaxWidth(),
                                            horizontalArrangement = Arrangement.SpaceBetween,
                                            verticalAlignment = Alignment.CenterVertically,
                                        ) {
                                            Text("On-Screen Touch Gamepad", color = Color.White, fontSize = 14.sp)
                                            Switch(
                                                checked = showTouchGamepad,
                                                onCheckedChange = { showTouchGamepad = it },
                                            )
                                        }
                                    }

                                    // Launch Mode
                                    Column(
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .background(surface, RoundedCornerShape(14.dp))
                                            .border(1.dp, border, RoundedCornerShape(14.dp))
                                            .padding(16.dp),
                                        verticalArrangement = Arrangement.spacedBy(10.dp),
                                    ) {
                                        Text("Default Launch Mode", color = Color.White, fontSize = 16.sp, fontWeight = FontWeight.Bold)
                                        MobileLaunchMode.entries.forEach { mode ->
                                            val active = selectedMode == mode
                                            Box(
                                                modifier = Modifier
                                                    .fillMaxWidth()
                                                    .background(
                                                        if (active) accent.copy(alpha = 0.18f) else surfaceElevated,
                                                        RoundedCornerShape(8.dp),
                                                    )
                                                    .border(1.dp, if (active) accent else border, RoundedCornerShape(8.dp))
                                                    .clickable { selectedMode = mode }
                                                    .padding(horizontal = 14.dp, vertical = 11.dp),
                                            ) {
                                                Text(mode.label, color = if (active) accent else Color.White, fontSize = 13.sp)
                                            }
                                        }
                                    }

                                    // PC Pairing Management
                                    Column(
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .background(surface, RoundedCornerShape(14.dp))
                                            .border(1.dp, border, RoundedCornerShape(14.dp))
                                            .padding(16.dp),
                                        verticalArrangement = Arrangement.spacedBy(10.dp),
                                    ) {
                                        Text("Paired PC Host", color = Color.White, fontSize = 16.sp, fontWeight = FontWeight.Bold)
                                        Text(
                                            text = if (ticketInput.isNotBlank()) "Saved PC remembers your key for automatic Wi-Fi and internet reconnect." else "No PC paired yet.",
                                            color = muted,
                                            fontSize = 12.sp,
                                        )
                                        Button(
                                            onClick = { view = ConsoleView.QR_SCANNER },
                                            modifier = Modifier.fillMaxWidth(),
                                            colors = ButtonDefaults.buttonColors(containerColor = accent, contentColor = accentInk),
                                        ) {
                                            Text("Scan PC QR Code", fontWeight = FontWeight.Bold)
                                        }
                                        OutlinedButton(
                                            onClick = { showPairDialog = true },
                                            modifier = Modifier.fillMaxWidth(),
                                        ) {
                                            Text("Paste Ticket URI / Forget PC", color = Color.White)
                                        }
                                    }
                                }
                            }
                        }
                    }

                    // Clean 3-tab Bottom Bar (Home, Desktop, Settings)
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .background(surface)
                            .border(1.dp, border)
                            .padding(vertical = 8.dp),
                        horizontalArrangement = Arrangement.SpaceEvenly,
                    ) {
                        MainTab.entries.forEach { tab ->
                            val active = activeTab == tab
                            Column(
                                modifier = Modifier
                                    .weight(1f)
                                    .clickable { activeTab = tab }
                                    .padding(vertical = 6.dp),
                                horizontalAlignment = Alignment.CenterHorizontally,
                            ) {
                                Box(
                                    modifier = Modifier
                                        .width(24.dp)
                                        .height(3.dp)
                                        .clip(RoundedCornerShape(2.dp))
                                        .background(if (active) accent else Color.Transparent),
                                )
                                Spacer(modifier = Modifier.height(6.dp))
                                Text(
                                    text = tab.label,
                                    color = if (active) accent else muted,
                                    fontSize = 12.sp,
                                    fontWeight = if (active) FontWeight.Bold else FontWeight.Medium,
                                )
                            }
                        }
                    }
                }
            }

            // Xbox Cloud-inspired Game Detail view
            ConsoleView.GAME_DETAIL -> {
                val game = activeGame
                if (game == null) {
                    view = ConsoleView.MAIN
                } else {
                    Column(
                        modifier = Modifier
                            .fillMaxSize()
                            .statusBarsPadding()
                            .navigationBarsPadding()
                            .padding(18.dp),
                        verticalArrangement = Arrangement.spacedBy(16.dp),
                    ) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(
                                text = "< Back",
                                color = accent,
                                fontSize = 15.sp,
                                fontWeight = FontWeight.Bold,
                                modifier = Modifier
                                    .clickable { view = ConsoleView.MAIN }
                                    .padding(vertical = 6.dp, horizontal = 4.dp),
                            )
                            Text(game.tag, color = muted, fontSize = 12.sp)
                        }

                        Box(
                            modifier = Modifier
                                .fillMaxWidth()
                                .height(200.dp)
                                .clip(RoundedCornerShape(16.dp))
                                .background(
                                    Brush.linearGradient(
                                        listOf(Color(0xFF1E3A8A), Color(0xFF141E33), Color(0xFF081416)),
                                    ),
                                )
                                .border(1.dp, border, RoundedCornerShape(16.dp))
                                .padding(20.dp),
                            contentAlignment = Alignment.BottomStart,
                        ) {
                            GameCover(game.appId, localArt[game.id], Modifier.matchParentSize())
                            Column(Modifier.background(Color.Black.copy(alpha=.72f)).padding(10.dp),verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                Text(game.title, color = Color.White, fontSize = 26.sp, fontWeight = FontWeight.ExtraBold)
                                Text(
                                    text = "${negotiatedW}x${negotiatedH} • ${negotiatedFps}Hz • ${if (vsyncPacerEnabled) "VSync Pacer" else "Raw"}",
                                    color = accent,
                                    fontSize = 12.sp,
                                    fontWeight = FontWeight.SemiBold,
                                )
                            }
                        }

                        Text("Launch Mode", color = muted, fontSize = 12.sp, fontWeight = FontWeight.Bold)
                        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            MobileLaunchMode.entries.forEach { mode ->
                                val active = selectedMode == mode
                                Box(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .background(
                                            if (active) accent.copy(alpha = 0.18f) else surface,
                                            RoundedCornerShape(10.dp),
                                        )
                                        .border(1.dp, if (active) accent else border, RoundedCornerShape(10.dp))
                                        .clickable { selectedMode = mode }
                                        .padding(horizontal = 14.dp, vertical = 12.dp),
                                ) {
                                    Text(mode.label, color = if (active) accent else Color.White, fontSize = 14.sp)
                                }
                            }
                        }

                        Spacer(modifier = Modifier.weight(1f))

                        Button(
                            onClick = { launchSelectedGame(game) },
                            modifier = Modifier.fillMaxWidth().height(52.dp),
                            colors = ButtonDefaults.buttonColors(containerColor = accent, contentColor = accentInk),
                            shape = RoundedCornerShape(12.dp),
                        ) {
                            Text("PLAY GAME", fontSize = 16.sp, fontWeight = FontWeight.ExtraBold)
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
                        color = muted,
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
                            colors = ButtonDefaults.buttonColors(containerColor = accent, contentColor = accentInk),
                        ) {
                            Text("Open Stream Now", fontWeight = FontWeight.Bold)
                        }
                        OutlinedButton(onClick = { closeGame() }) {
                            Text("Cancel")
                        }
                    }
                }
            }

            ConsoleView.IN_GAME -> {
                Box(modifier = Modifier.fillMaxSize()) {
                    AndroidView(
                        modifier = if(phoneDisplay) Modifier.align(Alignment.Center).aspectRatio(videoAspect) else Modifier.fillMaxSize(),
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

                    if (showStatsHud) {
                        val pacerLabel = if (vsyncPacerEnabled) "VSync ${negotiatedFps}Hz" else "Raw"
                        val notePart = if (statusBannerNote.isNotBlank()) " | $statusBannerNote" else ""
                        Text(
                            text = "${activeGame?.title ?: "Desktop"} | $connectionPath | ${liveFps}/${requestedFpsCap}fps ($pacerLabel) | ${liveRttMs}ms | ${liveBitrateKbps} kbps | FEC $liveFecPct%$notePart",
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
                                    .border(1.dp, accent, RoundedCornerShape(6.dp))
                                    .clickable { showStatsHud = false }
                                    .padding(horizontal = 10.dp, vertical = 6.dp),
                            ) {
                                Text(
                                    text = "Hide HUD",
                                    color = accent,
                                    fontSize = 11.sp,
                                )
                            }
                            Box(
                                modifier = Modifier
                                    .background(Color(0xCC0D1014), RoundedCornerShape(6.dp))
                                    .border(1.dp, if (vsyncPacerEnabled) accent else border, RoundedCornerShape(6.dp))
                                    .clickable {
                                        vsyncPacerEnabled = !vsyncPacerEnabled
                                        videoDecoder.setVsyncPacingEnabled(vsyncPacerEnabled)
                                    }
                                    .padding(horizontal = 10.dp, vertical = 6.dp),
                            ) {
                                Text(
                                    text = if (vsyncPacerEnabled) "VSync" else "Raw",
                                    color = if (vsyncPacerEnabled) accent else Color.White,
                                    fontSize = 11.sp,
                                )
                            }
                            Box(
                                modifier = Modifier
                                    .background(Color(0xCC0D1014), RoundedCornerShape(6.dp))
                                    .border(1.dp, if (showTouchGamepad) accent else border, RoundedCornerShape(6.dp))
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
                                        closeGame()
                                    }
                                    .padding(horizontal = 10.dp, vertical = 6.dp),
                            ) {
                                Text(text = "Exit", color = Color.White, fontSize = 11.sp, fontWeight = FontWeight.Bold)
                            }
                        }
                    } else {
                        Box(
                            modifier = Modifier
                                .align(Alignment.TopEnd)
                                .padding(8.dp)
                                .background(Color(0x330D1014), RoundedCornerShape(6.dp))
                                .clickable { showStatsHud = true }
                                .padding(horizontal = 8.dp, vertical = 4.dp),
                        ) {
                            Text(text = "•••", color = Color(0x66FFFFFF), fontSize = 11.sp)
                        }
                    }
                }
            }
        }

        if (showPairDialog) {
            AlertDialog(
                onDismissRequest = { showPairDialog = false },
                title = { Text("Pair with PC Host") },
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
                                    hostName = ""
                                    hostStatus = "Not Paired"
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

private val covers = android.util.LruCache<String, android.graphics.Bitmap>(12)
@Composable
private fun GameCover(appId: String, local: android.graphics.Bitmap?, modifier: Modifier) {
    if(local != null) {
        androidx.compose.foundation.Image(local.asImageBitmap(),null,modifier,contentScale=androidx.compose.ui.layout.ContentScale.Crop)
        return
    }
    if (!appId.matches(Regex("[0-9]+"))) return
    val bitmap by produceState<android.graphics.Bitmap?>(covers.get(appId), appId) {
        value = covers.get(appId) ?: kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
            runCatching {
                val c = java.net.URL("https://cdn.akamai.steamstatic.com/steam/apps/$appId/header.jpg").openConnection()
                c.connectTimeout=3000
                c.readTimeout=4000
                c.getInputStream().use {android.graphics.BitmapFactory.decodeStream(it)}?.also {covers.put(appId,it)}
            }.getOrNull()
        }
    }
    bitmap?.let { androidx.compose.foundation.Image(it.asImageBitmap(), null, modifier, contentScale=androidx.compose.ui.layout.ContentScale.Crop) }
}
