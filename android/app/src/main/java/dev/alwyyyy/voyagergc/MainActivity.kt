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
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.Crossfade
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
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
    LIBRARY("Library"),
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
    val fallbackImageUrl: String = "",
)

class MainActivity : ComponentActivity() {
    private var gamepadHandler: GamepadHandler? = null
    private var sensorHelper: ControllerSensorHelper? = null
    private val videoDecoder = VideoSurfaceDecoder()
    private val audioPlayer = AudioStreamPlayer()
    private var nativeHandle: Long = 0L
    private var nativeLoadedFlag: Boolean = false
    private var physicalGamepadState = MobileGamepadState()
    private var overlayGamepadState = MobileGamepadState()

    private fun clampStickSum(a: Short, b: Short): Int =
        (a.toInt() + b.toInt()).coerceIn(-32767, 32767)

    private fun sendCombinedGamepadToHost() {
        val h = nativeHandle
        if (nativeLoadedFlag && h != 0L) {
            val p = physicalGamepadState
            val o = overlayGamepadState
            VoyagerBridge.nativeSendGamepad(
                h,
                p.buttonsMask or o.buttonsMask,
                maxOf(p.leftTrigger, o.leftTrigger),
                maxOf(p.rightTrigger, o.rightTrigger),
                clampStickSum(p.leftStickX, o.leftStickX),
                clampStickSum(p.leftStickY, o.leftStickY),
                clampStickSum(p.rightStickX, o.rightStickX),
                clampStickSum(p.rightStickY, o.rightStickY),
            )
        }
    }

    private fun sendMouseToHost(
        dx: Int,
        dy: Int,
        absX: Int,
        absY: Int,
        isAbsolute: Boolean,
        buttons: Int,
        wheelY: Int,
        wheelX: Int,
    ) {
        val h = nativeHandle
        if (nativeLoadedFlag && h != 0L) {
            VoyagerBridge.nativeSendMouse(h, dx, dy, absX, absY, isAbsolute, buttons, wheelY, wheelX)
        }
    }

    private fun applyGamepadConfig(
        config: GamepadConfig,
        inGame: Boolean,
        activeController: android.view.InputDevice?,
    ) {
        gamepadHandler?.close()
        sensorHelper?.close()
        val handler = GamepadHandler(
            config = config,
            onMouseDelta = { dx, dy, wheelY, buttonsMask ->
                sendMouseToHost(dx, dy, 0, 0, false, buttonsMask, wheelY, 0)
            },
            onInputChanged = { state ->
                physicalGamepadState = state
                sendCombinedGamepadToHost()
            },
        )
        gamepadHandler = handler
        val sensors = ControllerSensorHelper(this, config) { yaw, pitch, seconds ->
            handler.applyGyro(yaw, pitch, seconds)
        }
        sensorHelper = sensors
        if (inGame && config.enableMotionSensors) {
            sensors.start(activeController)
        }
    }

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
        nativeLoadedFlag = nativeLoaded
        val metrics = resources.displayMetrics
        val screenW = maxOf(metrics.widthPixels, metrics.heightPixels)
        val screenH = minOf(metrics.widthPixels, metrics.heightPixels)
        val displayHz = detectDisplayRefreshHz()
        val hasPhysicalGamepad = VoyagerBridge.detectPhysicalGamepadConnected()

        val initialSettings = MoonlightSettingsState.load(prefs, displayHz.roundToInt(), hasPhysicalGamepad)
        videoDecoder.setTargetFrameRate(initialSettings.resolveEffectiveFps(displayHz.roundToInt()), displayHz)
        videoDecoder.setFramePacingMode(initialSettings.framePacing)
        videoDecoder.setDisplayOptions(
            initialSettings.allowRefreshRateDrop,
            initialSettings.forceFullRange,
            initialSettings.enableHdr,
        )
        audioPlayer.setSystemEqualizerEnabled(this, initialSettings.enableSystemEqualizer)

        val profileJson = VoyagerBridge.buildDeviceProfileJson(
            caps = decoderCaps,
            screenW = screenW,
            screenH = screenH,
            displayRefreshHz = displayHz.roundToInt(),
            bluetoothGamepadActive = hasPhysicalGamepad,
            wifiBand5Ghz = true,
        )

        applyGamepadConfig(initialSettings.toGamepadConfig(), inGame = false, activeController = null)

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
                onSendOverlayGamepad = { state ->
                    overlayGamepadState = state
                    sendCombinedGamepadToHost()
                },
                onSendMouse = { dx, dy, ax, ay, isAbs, btns, wy, wx ->
                    sendMouseToHost(dx, dy, ax, ay, isAbs, btns, wy, wx)
                },
                onUpdateGamepadConfig = { cfg, inGame, dev ->
                    applyGamepadConfig(cfg, inGame, dev)
                },
                onGamepadRumble = { low, high ->
                    gamepadHandler?.onGamepadRumble(this@MainActivity, low, high)
                },
                onHandleChanged = { nativeHandle = it },
                runOnUi = { block -> runOnUiThread(block) },
            )
        }
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (gamepadHandler?.handleKeyEvent(event) == true) return true
        return super.dispatchKeyEvent(event)
    }

    override fun dispatchGenericMotionEvent(event: MotionEvent): Boolean {
        if (gamepadHandler?.handleMotionEvent(event) == true) return true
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
        sensorHelper?.close()
        gamepadHandler?.close()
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
    onSendOverlayGamepad: (MobileGamepadState) -> Unit,
    onSendMouse: (Int, Int, Int, Int, Boolean, Int, Int, Int) -> Unit,
    onUpdateGamepadConfig: (GamepadConfig, Boolean, android.view.InputDevice?) -> Unit,
    onGamepadRumble: (Int, Int) -> Unit,
    onHandleChanged: (Long) -> Unit,
    runOnUi: (() -> Unit) -> Unit,
) {
    val panelHzInt = displayRefreshHz.roundToInt().coerceIn(30, 240)
    var view by remember { mutableStateOf(ConsoleView.MAIN) }
    var activeTab by remember { mutableStateOf(MainTab.HOME) }
    var selectedMode by remember { mutableStateOf(MobileLaunchMode.PRIVATE_MONITOR_OFF) }
    var videoAspect by remember { mutableFloatStateOf(16f / 9f) }
    val ctx = androidx.compose.ui.platform.LocalContext.current
    val profilePrefs = remember { ctx.getSharedPreferences("voyager_prefs", Context.MODE_PRIVATE) }
    var mlSettings by remember {
        mutableStateOf(MoonlightSettingsState.load(profilePrefs, panelHzInt, hasPhysicalGamepad))
    }
    fun updateSettings(next: MoonlightSettingsState) {
        mlSettings = next
        next.save(profilePrefs)
    }
    var controllerLayout by remember {
        mutableStateOf(ControllerLayoutState.load(profilePrefs))
    }
    fun updateControllerLayout(next: ControllerLayoutState) {
        controllerLayout = next
        next.save(profilePrefs)
    }
    var editingControllerLayout by remember { mutableStateOf(false) }
    var detectedGamepads by remember { mutableStateOf<List<android.view.InputDevice>>(emptyList()) }
    val effectiveFpsCap = mlSettings.resolveEffectiveFps(panelHzInt)

    DisposableEffect(mlSettings.autoDetectGamepad) {
        val observer = mlSettings.toGamepadConfig().observeGamepads(ctx) { list ->
            detectedGamepads = list
        }
        onDispose { observer.close() }
    }

    LaunchedEffect(
        mlSettings.framePacing,
        mlSettings.allowRefreshRateDrop,
        mlSettings.forceFullRange,
        mlSettings.enableHdr,
        effectiveFpsCap,
    ) {
        videoDecoder.setTargetFrameRate(effectiveFpsCap, displayRefreshHz)
        videoDecoder.setFramePacingMode(mlSettings.framePacing)
        videoDecoder.setDisplayOptions(
            mlSettings.allowRefreshRateDrop,
            mlSettings.forceFullRange,
            mlSettings.enableHdr,
        )
    }

    LaunchedEffect(mlSettings.enableSystemEqualizer) {
        audioPlayer.setSystemEqualizerEnabled(ctx, mlSettings.enableSystemEqualizer)
    }

    LaunchedEffect(mlSettings.toGamepadConfig(), view, detectedGamepads) {
        onUpdateGamepadConfig(
            mlSettings.toGamepadConfig(),
            view == ConsoleView.IN_GAME,
            detectedGamepads.firstOrNull(),
        )
    }

    val localArt = remember { mutableStateMapOf<String, android.graphics.Bitmap>() }
    val recentIds = remember { mutableStateListOf<String>() }
    var activeGame by remember { mutableStateOf<LibraryGameCard?>(null) }
    var searchQuery by remember { mutableStateOf("") }
    var sourceFilter by remember { mutableStateOf("All") }
    var libraryTab by remember { mutableStateOf("my") }
    val storeResults = remember { mutableStateListOf<LibraryGameCard>() }
    var storeLoading by remember { mutableStateOf(false) }
    var downloadStoreGame by remember { mutableStateOf<LibraryGameCard?>(null) }
    var showAddDialog by remember { mutableStateOf(false) }
    var showPairDialog by remember { mutableStateOf(false) }
    var showProfileDialog by remember { mutableStateOf(false) }
    var profileName by remember { mutableStateOf(profilePrefs.getString("profile_name", "") ?: "") }
    var profileColorHex by remember { mutableStateOf(profilePrefs.getString("profile_color", "#2563EB") ?: "#2563EB") }
    var profileAvatarBitmap by remember {
        mutableStateOf(
            runCatching {
                val f = java.io.File(ctx.filesDir, "profile_avatar.jpg")
                if (f.exists()) android.graphics.BitmapFactory.decodeFile(f.absolutePath) else null
            }.getOrNull(),
        )
    }
    var draftProfileName by remember { mutableStateOf(profileName) }
    val avatarPicker = rememberLauncherForActivityResult(ActivityResultContracts.GetContent()) { uri ->
        if (uri != null) {
            runCatching {
                ctx.contentResolver.openInputStream(uri)?.use { input ->
                    val raw = android.graphics.BitmapFactory.decodeStream(input)
                    if (raw != null) {
                        val size = minOf(raw.width, raw.height)
                        val cropped = android.graphics.Bitmap.createBitmap(
                            raw,
                            (raw.width - size) / 2,
                            (raw.height - size) / 2,
                            size,
                            size,
                        )
                        val scaled = android.graphics.Bitmap.createScaledBitmap(cropped, 256, 256, true)
                        val outFile = java.io.File(ctx.filesDir, "profile_avatar.jpg")
                        outFile.outputStream().use { out ->
                            scaled.compress(android.graphics.Bitmap.CompressFormat.JPEG, 88, out)
                        }
                        profileAvatarBitmap = scaled
                    }
                }
            }
        }
    }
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
    var liveStreamW by remember { mutableIntStateOf(0) }
    var liveStreamH by remember { mutableIntStateOf(0) }
    var liveCodecLabel by remember { mutableStateOf("H.264") }
    var liveRttExactMs by remember { mutableDoubleStateOf(0.0) }
    var liveJitterMs by remember { mutableDoubleStateOf(0.0) }
    var livePacketLossPct by remember { mutableDoubleStateOf(0.0) }
    var liveFrameLossPct by remember { mutableDoubleStateOf(0.0) }
    var liveFecRecPerSec by remember { mutableDoubleStateOf(0.0) }
    var liveAcceptedFps by remember { mutableDoubleStateOf(0.0) }
    var liveDecodeMs by remember { mutableDoubleStateOf(0.0) }
    var liveQueuedFrames by remember { mutableIntStateOf(0) }
    var liveDroppedFrames by remember { mutableLongStateOf(0L) }
    var statsPopupExpanded by remember { mutableStateOf(mlSettings.showPerfStats) }
    var postStreamReport by remember { mutableStateOf<PostStreamLatencyReport?>(null) }
    var sessionStartedMs by remember { mutableLongStateOf(0L) }
    var sessionRttSum by remember { mutableDoubleStateOf(0.0) }
    var sessionJitterSum by remember { mutableDoubleStateOf(0.0) }
    var sessionLossSum by remember { mutableDoubleStateOf(0.0) }
    var sessionFpsSum by remember { mutableDoubleStateOf(0.0) }
    var sessionSamples by remember { mutableIntStateOf(0) }
    var splashStatus by remember { mutableStateOf("Starting game on PC...") }

    LaunchedEffect(view, mlSettings.showPerfStats) {
        if (view == ConsoleView.IN_GAME) {
            statsPopupExpanded = mlSettings.showPerfStats
        }
    }

    LaunchedEffect(view) {
        if (view == ConsoleView.IN_GAME) {
            while (true) {
                val snap = videoDecoder.snapshotStats()
                liveDecodeMs = snap.decodeMs
                liveQueuedFrames = snap.queuedFrames
                liveDroppedFrames = snap.droppedFrames
                kotlinx.coroutines.delay(500)
            }
        }
    }

    val games = remember { mutableStateListOf<LibraryGameCard>() }

    // Voyager Dark Charcoal + Dynamic Theme Color (default Voyager Blue)
    val activeTheme = resolveVoyagerTheme(mlSettings.themeId)
    val bg = Color(0xFF151619)
    val sidebarBg = Color(0xFF1B1C20)
    val surface = Color(0xFF23252B)
    val surfaceElevated = Color(0xFF2C2F37)
    val border = Color(0xFF30343E)
    val playGreen = activeTheme.primary
    val accent = activeTheme.accent
    val accentInk = activeTheme.onAccent
    val muted = Color(0xFFA3A8B5)

    LaunchedEffect(view, editingControllerLayout) {
        onRequestLandscape(view == ConsoleView.IN_GAME || view == ConsoleView.SPLASH_LOADING || editingControllerLayout)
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
        val streamFps = mlSettings.resolveEffectiveFps(panelHzInt)
        val isPhone = mlSettings.isPhoneDisplayMode()
        val (streamW, streamH) = mlSettings.resolveStreamDimensions(negotiatedW, negotiatedH) { phoneSize() }
        val codecId = mlSettings.resolveCodecId(decoderCaps.supportsHevc, streamH)
        val manualBitrateKbps = mlSettings.resolveManualBitrateKbps()
        sessionStartedMs = System.currentTimeMillis()
        sessionRttSum = 0.0
        sessionJitterSum = 0.0
        sessionLossSum = 0.0
        sessionFpsSum = 0.0
        sessionSamples = 0
        liveStreamW = streamW
        liveStreamH = streamH
        liveCodecLabel = when (codecId) {
            2 -> "HEVC"
            0 -> "JPEG"
            else -> "H.264"
        }
        statsPopupExpanded = mlSettings.showPerfStats
        videoDecoder.setTargetFrameRate(streamFps, displayRefreshHz)
        videoDecoder.setFramePacingMode(mlSettings.framePacing)
        videoDecoder.setDisplayOptions(
            mlSettings.allowRefreshRateDrop,
            mlSettings.forceFullRange,
            mlSettings.enableHdr,
        )
        VoyagerBridge.nativeStartStream(
            handle,
            streamW,
            streamH,
            streamFps,
            codecId,
            isPhone,
            manualBitrateKbps,
            mlSettings.forceFullRange,
            mlSettings.enableHdr,
        )
    }

    var launchId by remember { mutableStateOf<String?>(null) }
    fun closeGame() {
        val wasInGame = view == ConsoleView.IN_GAME
        val snapBeforeStop = videoDecoder.snapshotStats()
        launchId = null
        if (nativeLoaded && sessionHandle != 0L) VoyagerBridge.nativeStopStream(sessionHandle)
        videoDecoder.stopCodec()
        view = ConsoleView.MAIN
        if (wasInGame && mlSettings.showPostStreamLatency && sessionStartedMs > 0L) {
            val summary = videoDecoder.consumeSessionSummary()
            val durationMs = summary?.durationMs ?: (System.currentTimeMillis() - sessionStartedMs).coerceAtLeast(1000L)
            val samples = sessionSamples.coerceAtLeast(1)
            val avgRtt = if (sessionSamples > 0) sessionRttSum / samples else liveRttExactMs
            val avgJitter = if (sessionSamples > 0) sessionJitterSum / samples else liveJitterMs
            val avgLoss = if (sessionSamples > 0) sessionLossSum / samples else maxOf(livePacketLossPct, liveFrameLossPct)
            val avgFps = summary?.avgFps?.takeIf { it > 0.1 }
                ?: if (sessionSamples > 0) sessionFpsSum / samples else liveAcceptedFps
            val avgDecode = summary?.avgDecodeMs?.takeIf { it > 0.0 } ?: snapBeforeStop.decodeMs
            val drops = summary?.droppedFrames ?: snapBeforeStop.droppedFrames
            val resLabel = if (liveStreamW > 0 && liveStreamH > 0) "${liveStreamW}x${liveStreamH}" else "${negotiatedW}x${negotiatedH}"
            postStreamReport = PostStreamLatencyReport(
                title = activeGame?.title ?: "Windows Desktop",
                resolution = resLabel,
                codecLabel = liveCodecLabel,
                connectionPath = connectionPath,
                durationMs = durationMs,
                avgFps = avgFps,
                avgRttMs = avgRtt,
                avgJitterMs = avgJitter,
                avgDecodeMs = avgDecode,
                avgPacketLossPct = avgLoss,
                droppedFrames = drops,
            )
            sessionStartedMs = 0L
        }
    }
    androidx.activity.compose.BackHandler(enabled = editingControllerLayout) { editingControllerLayout = false }
    androidx.activity.compose.BackHandler(enabled = !editingControllerLayout && (view == ConsoleView.IN_GAME || view == ConsoleView.SPLASH_LOADING)) { closeGame() }

    fun launchSelectedGame(game: LibraryGameCard) {
        recentIds.remove(game.id)
        recentIds.add(0, game.id)
        if (recentIds.size > 6) recentIds.removeAt(recentIds.lastIndex)
        launchId = game.id
        activeGame = game
        splashStatus = "Launching ${game.title}..."
        view = ConsoleView.SPLASH_LOADING
        if (nativeLoaded && sessionHandle != 0L) {
            val (width, height) = if (mlSettings.isPhoneDisplayMode()) phoneSize() else 0 to 0
            VoyagerBridge.nativeLaunchGame(sessionHandle, game.id, selectedMode.code, width, height)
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
                val codecName = when (codecId) {
                    2 -> "HEVC"
                    0 -> "JPEG"
                    else -> "H.264"
                }
                if (aspect != videoAspect || width != liveStreamW || height != liveStreamH || codecName != liveCodecLabel) {
                    runOnUi {
                        videoAspect = aspect
                        liveStreamW = width
                        liveStreamH = height
                        liveCodecLabel = codecName
                    }
                }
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

            override fun onStreamStatsJson(json: String) {
                runOnUi {
                    runCatching {
                        val obj = JSONObject(json)
                        val rtt = obj.optDouble("rtt_ms", liveRttMs.toDouble())
                        val jitter = obj.optDouble("rtt_jitter_ms", 0.0)
                        val pktLoss = obj.optDouble("packet_loss_pct", 0.0)
                        val frmLoss = obj.optDouble("frame_loss_pct", 0.0)
                        val fecRec = obj.optDouble("fec_recoveries_per_second", 0.0)
                        val accFps = obj.optDouble("accepted_fps", liveFps.toDouble())
                        liveRttExactMs = rtt
                        liveJitterMs = jitter
                        livePacketLossPct = pktLoss
                        liveFrameLossPct = frmLoss
                        liveFecRecPerSec = fecRec
                        liveAcceptedFps = accFps
                        if (sessionStartedMs > 0L) {
                            sessionRttSum += rtt
                            sessionJitterSum += jitter
                            sessionLossSum += maxOf(pktLoss, frmLoss)
                            sessionFpsSum += accFps
                            sessionSamples += 1
                        }
                    }
                }
            }

            override fun onGamepadRumble(lowFreq: Int, highFreq: Int) {
                onGamepadRumble(lowFreq, highFreq)
            }
        }

        val handle = VoyagerBridge.nativeStartSession(
            cleanUri,
            decoderCaps.modelName,
            profileJson,
            720,
            effectiveFpsCap,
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

    LaunchedEffect(searchQuery, libraryTab) {
        val q = searchQuery.trim()
        if (q.length < 2) {
            storeResults.clear()
            storeLoading = false
            return@LaunchedEffect
        }
        kotlinx.coroutines.delay(300)
        storeLoading = true
        val found = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
            searchSteamStoreCatalog(q)
        }
        storeResults.clear()
        storeResults.addAll(found)
        storeLoading = false
    }

    val isOnline = connectionPath != "Offline"
    val s = mlSettings.strings()
    fun tabLabel(tab: MainTab): String = when (tab) {
        MainTab.HOME -> s.tabHome
        MainTab.LIBRARY -> s.tabLibrary
        MainTab.DESKTOP -> s.tabDesktop
        MainTab.SETTINGS -> s.tabSettings
    }
    fun launchModeLabel(mode: MobileLaunchMode): String = when (mode) {
        MobileLaunchMode.PRIVATE_MONITOR_OFF -> s.modePrivate
        MobileLaunchMode.GHOST_BACKGROUND -> s.modeGhost
        MobileLaunchMode.DESKTOP -> s.modeDesktop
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
                        view = ConsoleView.MAIN
                        activeTab = MainTab.HOME
                        connectWithTicket(scannedUri)
                    },
                    onClose = { view = ConsoleView.MAIN },
                )
            }

            ConsoleView.MAIN -> {
                val filteredGames = games.filter { g ->
                    val srcOk = sourceFilter == "All" || g.tag.equals(sourceFilter, ignoreCase = true)
                    val qOk = searchQuery.isBlank() || g.title.contains(searchQuery.trim(), ignoreCase = true)
                    srcOk && qOk
                }
                val heroGame = activeGame ?: recentIds.firstOrNull()?.let { rid -> games.find { it.id == rid } } ?: filteredGames.firstOrNull() ?: games.firstOrNull()

                BoxWithConstraints(
                    modifier = Modifier
                        .fillMaxSize()
                        .background(bg),
                ) {
                    val isWide = maxWidth >= 640.dp
                    val gridColumns = if (isWide) 4 else 2

                    val mainContent: @Composable (Modifier) -> Unit = { contentMod ->
                        Box(modifier = contentMod.background(bg)) {
                            // Dynamic full-bleed atmospheric game hero banner with smooth Crossfade
                            if (heroGame != null && (activeTab == MainTab.HOME || activeTab == MainTab.LIBRARY)) {
                                Crossfade(
                                    targetState = heroGame,
                                    animationSpec = tween(320),
                                    label = "heroBannerCrossfade",
                                ) { currentHero ->
                                    Box(
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .height(if (activeTab == MainTab.HOME) 250.dp else 185.dp),
                                    ) {
                                        GameArtwork(
                                            title = currentHero.title,
                                            appId = currentHero.appId,
                                            local = localArt[currentHero.id],
                                            isHero = true,
                                            fallbackUrl = currentHero.fallbackImageUrl,
                                            modifier = Modifier.fillMaxSize(),
                                        )
                                        Box(
                                            modifier = Modifier
                                                .fillMaxSize()
                                                .background(
                                                    Brush.verticalGradient(
                                                        listOf(
                                                            Color(0x55151619),
                                                            Color(0xBB151619),
                                                            bg,
                                                        ),
                                                    ),
                                                ),
                                        )
                                    }
                                }
                            }

                            Column(modifier = Modifier.fillMaxSize()) {
                                // Edge-to-edge hero behind, foreground search & avatars safely below camera cutout
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .then(
                                            if (!isWide) {
                                                Modifier
                                                    .displayCutoutPadding()
                                                    .statusBarsPadding()
                                                    .padding(start = 14.dp, end = 14.dp, top = 16.dp, bottom = 10.dp)
                                            } else {
                                                Modifier
                                                    .statusBarsPadding()
                                                    .padding(start = 16.dp, end = 16.dp, top = 12.dp, bottom = 10.dp)
                                            },
                                        ),
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    if (!isWide) {
                                        PcHostAvatarButton(
                                            isOnline = isOnline,
                                            accent = accent,
                                            surface = surface,
                                            border = border,
                                            bg = bg,
                                            onClick = { showPairDialog = true },
                                        )
                                        val badgeColor = runCatching {
                                            Color(android.graphics.Color.parseColor(profileColorHex))
                                        }.getOrDefault(playGreen)
                                        Box(
                                            modifier = Modifier
                                                .size(42.dp)
                                                .clip(CircleShape)
                                                .background(badgeColor)
                                                .border(1.5.dp, Color.White.copy(alpha = 0.45f), CircleShape)
                                                .clickable {
                                                    draftProfileName = profileName
                                                    showProfileDialog = true
                                                },
                                            contentAlignment = Alignment.Center,
                                        ) {
                                            val bmp = profileAvatarBitmap
                                            if (bmp != null) {
                                                androidx.compose.foundation.Image(
                                                    bitmap = bmp.asImageBitmap(),
                                                    contentDescription = "Profile",
                                                    modifier = Modifier.fillMaxSize(),
                                                    contentScale = androidx.compose.ui.layout.ContentScale.Crop,
                                                )
                                            }
                                        }
                                    }
                                    OutlinedTextField(
                                        value = searchQuery,
                                        onValueChange = {
                                            searchQuery = it
                                            if (activeTab != MainTab.HOME && activeTab != MainTab.LIBRARY) {
                                                activeTab = MainTab.LIBRARY
                                            }
                                        },
                                        placeholder = { Text(s.searchPlaceholder, color = muted, fontSize = 13.sp) },
                                        singleLine = true,
                                        modifier = Modifier
                                            .weight(1f)
                                            .heightIn(min = 46.dp),
                                        shape = RoundedCornerShape(999.dp),
                                        colors = OutlinedTextFieldDefaults.colors(
                                            focusedContainerColor = surface.copy(alpha = 0.9f),
                                            unfocusedContainerColor = surface.copy(alpha = 0.85f),
                                            focusedBorderColor = Color.White,
                                            unfocusedBorderColor = border,
                                            focusedTextColor = Color.White,
                                            unfocusedTextColor = Color.White,
                                        ),
                                    )
                                }

                                // Tab body with smooth Xbox-style fade + slide transition
                                AnimatedContent(
                                    targetState = activeTab,
                                    modifier = Modifier.weight(1f).fillMaxWidth(),
                                    transitionSpec = {
                                        (fadeIn(tween(200)) + slideInVertically(tween(220)) { it / 18 }) togetherWith fadeOut(tween(140))
                                    },
                                    label = "tabTransition",
                                ) { currentTab ->
                                    Box(modifier = Modifier.fillMaxSize()) {
                                        when (currentTab) {
                                        MainTab.HOME -> {
                                            if (ticketInput.isBlank() && games.isEmpty()) {
                                                Column(
                                                    modifier = Modifier
                                                        .align(Alignment.Center)
                                                        .padding(20.dp)
                                                        .fillMaxWidth()
                                                        .clip(RoundedCornerShape(14.dp))
                                                        .background(surface)
                                                        .border(1.dp, border, RoundedCornerShape(14.dp))
                                                        .padding(22.dp),
                                                    verticalArrangement = Arrangement.spacedBy(12.dp),
                                                ) {
                                                    Text(
                                                        text = s.connectPcTitle,
                                                        color = Color.White,
                                                        fontSize = 20.sp,
                                                        fontWeight = FontWeight.Bold,
                                                    )
                                                    Text(
                                                        text = s.connectPcBody,
                                                        color = muted,
                                                        fontSize = 13.sp,
                                                    )
                                                    Button(
                                                        onClick = { view = ConsoleView.QR_SCANNER },
                                                        modifier = Modifier.fillMaxWidth().height(48.dp),
                                                        colors = ButtonDefaults.buttonColors(
                                                            containerColor = playGreen,
                                                            contentColor = Color.White,
                                                        ),
                                                        shape = RoundedCornerShape(8.dp),
                                                    ) {
                                                        Text(s.scanQrCode, fontSize = 15.sp, fontWeight = FontWeight.Bold)
                                                    }
                                                    OutlinedButton(
                                                        onClick = { showPairDialog = true },
                                                        modifier = Modifier.fillMaxWidth().height(46.dp),
                                                        shape = RoundedCornerShape(8.dp),
                                                    ) {
                                                        Text(s.pasteTicketUri, color = Color.White)
                                                    }
                                                }
                                            } else {
                                                LazyVerticalGrid(
                                                    columns = GridCells.Fixed(gridColumns),
                                                    contentPadding = PaddingValues(start = 14.dp, end = 14.dp, top = if (isWide) 92.dp else 72.dp, bottom = 18.dp),
                                                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                                                    verticalArrangement = Arrangement.spacedBy(10.dp),
                                                    modifier = Modifier.fillMaxSize(),
                                                ) {
                                                    item(span = { GridItemSpan(gridColumns) }) {
                                                        Row(
                                                            modifier = Modifier.fillMaxWidth(),
                                                            horizontalArrangement = Arrangement.SpaceBetween,
                                                            verticalAlignment = Alignment.CenterVertically,
                                                        ) {
                                                            Text(
                                                                text = s.jumpBackIn,
                                                                color = Color.White,
                                                                fontSize = 19.sp,
                                                                fontWeight = FontWeight.Bold,
                                                            )
                                                            Text(
                                                                text = if (isOnline) s.seeAll else hostStatus,
                                                                color = if (isOnline) Color(0xFFD7DBE5) else muted,
                                                                fontSize = 12.sp,
                                                                fontWeight = FontWeight.SemiBold,
                                                                modifier = Modifier
                                                                    .clickable { activeTab = MainTab.LIBRARY }
                                                                    .padding(horizontal = 6.dp, vertical = 8.dp),
                                                            )
                                                        }
                                                    }

                                                    if (filteredGames.isEmpty()) {
                                                        item(span = { GridItemSpan(gridColumns) }) {
                                                            Column(
                                                                modifier = Modifier
                                                                    .fillMaxWidth()
                                                                    .clip(RoundedCornerShape(12.dp))
                                                                    .background(surface)
                                                                    .border(1.dp, border, RoundedCornerShape(12.dp))
                                                                    .padding(18.dp),
                                                                verticalArrangement = Arrangement.spacedBy(6.dp),
                                                            ) {
                                                                Text(
                                                                    text = if (isOnline) s.noGamesFound else s.connectingToPc,
                                                                    color = Color.White,
                                                                    fontSize = 16.sp,
                                                                    fontWeight = FontWeight.Bold,
                                                                )
                                                                Text(
                                                                    text = if (isOnline) s.noGamesTipOnline else s.noGamesTipOffline,
                                                                    color = muted,
                                                                    fontSize = 13.sp,
                                                                )
                                                            }
                                                        }
                                                    } else {
                                                        items(filteredGames.take(if (isWide) 8 else 6)) { game ->
                                                            XboxGameTile(
                                                                game = game,
                                                                localBitmap = localArt[game.id],
                                                                surface = surface,
                                                                border = border,
                                                                accent = accent,
                                                                onClick = {
                                                                    activeGame = game
                                                                    view = ConsoleView.GAME_DETAIL
                                                                },
                                                            )
                                                        }
                                                    }

                                                    // Quick Stream section (Desktop + Quality)
                                                    item(span = { GridItemSpan(gridColumns) }) {
                                                        Text(
                                                            text = s.quickStream,
                                                            color = Color.White,
                                                            fontSize = 18.sp,
                                                            fontWeight = FontWeight.Bold,
                                                            modifier = Modifier.padding(top = 12.dp, bottom = 2.dp),
                                                        )
                                                    }
                                                    item(span = { GridItemSpan(if (isWide) 2 else gridColumns) }) {
                                                        Row(
                                                            modifier = Modifier
                                                                .fillMaxWidth()
                                                                .clip(RoundedCornerShape(10.dp))
                                                                .background(surface)
                                                                .border(1.dp, border, RoundedCornerShape(10.dp))
                                                                .clickable { activeTab = MainTab.DESKTOP }
                                                                .padding(14.dp),
                                                            horizontalArrangement = Arrangement.SpaceBetween,
                                                            verticalAlignment = Alignment.CenterVertically,
                                                        ) {
                                                            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                                                Text(s.windowsDesktop, color = Color.White, fontSize = 14.sp, fontWeight = FontWeight.Bold)
                                                                Text(
                                                                    text = if (isOnline) "$connectionPath · ${effectiveFpsCap}fps" else s.waitingForHost,
                                                                    color = muted,
                                                                    fontSize = 12.sp,
                                                                )
                                                            }
                                                            Text(s.open, color = accent, fontSize = 12.sp, fontWeight = FontWeight.Bold)
                                                        }
                                                    }
                                                    item(span = { GridItemSpan(if (isWide) 2 else gridColumns) }) {
                                                        Row(
                                                            modifier = Modifier
                                                                .fillMaxWidth()
                                                                .clip(RoundedCornerShape(10.dp))
                                                                .background(surface)
                                                                .border(1.dp, border, RoundedCornerShape(10.dp))
                                                                .clickable { activeTab = MainTab.SETTINGS }
                                                                .padding(14.dp),
                                                            horizontalArrangement = Arrangement.SpaceBetween,
                                                            verticalAlignment = Alignment.CenterVertically,
                                                        ) {
                                                            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                                                Text(s.streamQuality, color = Color.White, fontSize = 14.sp, fontWeight = FontWeight.Bold)
                                                                Text(
                                                                    text = "${mlSettings.framePacing.name} · ${launchModeLabel(selectedMode)}",
                                                                    color = muted,
                                                                    fontSize = 12.sp,
                                                                )
                                                            }
                                                            Text(s.edit, color = accent, fontSize = 12.sp, fontWeight = FontWeight.Bold)
                                                        }
                                                    }
                                                }
                                            }
                                        }

                                        MainTab.LIBRARY -> {
                                            LazyVerticalGrid(
                                                columns = GridCells.Fixed(gridColumns),
                                                contentPadding = PaddingValues(14.dp),
                                                horizontalArrangement = Arrangement.spacedBy(10.dp),
                                                verticalArrangement = Arrangement.spacedBy(10.dp),
                                                modifier = Modifier.fillMaxSize(),
                                            ) {
                                                // Xbox underline tabs: My games / Steam Store
                                                item(span = { GridItemSpan(gridColumns) }) {
                                                    Row(
                                                        modifier = Modifier.fillMaxWidth(),
                                                        horizontalArrangement = Arrangement.spacedBy(22.dp),
                                                    ) {
                                                        listOf("my" to s.myGames, "full" to s.steamStore).forEach { (key, label) ->
                                                            val sel = libraryTab == key
                                                            Column(
                                                                modifier = Modifier
                                                                    .clickable { libraryTab = key }
                                                                    .padding(vertical = 6.dp),
                                                            ) {
                                                                Text(
                                                                    text = label,
                                                                    color = if (sel) Color.White else muted,
                                                                    fontSize = 14.sp,
                                                                    fontWeight = FontWeight.Bold,
                                                                )
                                                                Spacer(modifier = Modifier.height(6.dp))
                                                                Box(
                                                                    modifier = Modifier
                                                                        .width(72.dp)
                                                                        .height(2.5.dp)
                                                                        .background(if (sel) Color.White else Color.Transparent),
                                                                )
                                                            }
                                                        }
                                                    }
                                                }

                                                if (libraryTab == "full") {
                                                    item(span = { GridItemSpan(gridColumns) }) {
                                                        val q = searchQuery.trim()
                                                        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                                                            Text(
                                                                text = when {
                                                                    storeLoading -> s.searchingStore
                                                                    q.length >= 2 -> "${s.steamStore}: \"$q\" (${storeResults.size})"
                                                                    else -> s.storePromptHint
                                                                },
                                                                color = Color(0xFFC7CBD6),
                                                                fontSize = 12.sp,
                                                            )
                                                            if (q.length >= 2) {
                                                                OutlinedButton(
                                                                    onClick = { openHizSearch(ctx, q) },
                                                                    shape = RoundedCornerShape(8.dp),
                                                                ) {
                                                                    Text("${s.searchOnHizSearch}: \"$q\"", color = Color.White, fontSize = 12.sp)
                                                                }
                                                            }
                                                        }
                                                    }

                                                    items(storeResults) { item ->
                                                        XboxGameTile(
                                                            game = item,
                                                            localBitmap = null,
                                                            surface = surface,
                                                            border = border,
                                                            accent = accent,
                                                            onClick = { downloadStoreGame = item },
                                                        )
                                                    }
                                                } else {
                                                    // Filter pills: All / Steam / Epic / EA / Manual
                                                    item(span = { GridItemSpan(gridColumns) }) {
                                                        Row(
                                                            modifier = Modifier
                                                                .fillMaxWidth()
                                                                .horizontalScroll(rememberScrollState()),
                                                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                                                            verticalAlignment = Alignment.CenterVertically,
                                                        ) {
                                                            listOf("All", "Steam", "Epic", "Ea", "Manual").forEach { src ->
                                                                val active = sourceFilter == src
                                                                Box(
                                                                    modifier = Modifier
                                                                        .height(38.dp)
                                                                        .clip(RoundedCornerShape(999.dp))
                                                                        .background(if (active) Color(0xFFF5F6F8) else surface)
                                                                        .border(1.dp, if (active) Color.White else border, RoundedCornerShape(999.dp))
                                                                        .clickable { sourceFilter = src }
                                                                        .padding(horizontal = 15.dp),
                                                                    contentAlignment = Alignment.Center,
                                                                ) {
                                                                    Text(
                                                                        text = when (src) {
                                                                            "All" -> s.allFilter
                                                                            "Ea" -> "EA"
                                                                            else -> src
                                                                        },
                                                                        color = if (active) Color(0xFF151619) else Color(0xFFD7DBE5),
                                                                        fontSize = 12.sp,
                                                                        fontWeight = FontWeight.Bold,
                                                                    )
                                                                }
                                                            }
                                                        }
                                                    }

                                                    item(span = { GridItemSpan(gridColumns) }) {
                                                        Text(
                                                            text = "Showing ${filteredGames.size} games",
                                                            color = Color(0xFFC7CBD6),
                                                            fontSize = 12.sp,
                                                        )
                                                    }

                                                    if (filteredGames.isEmpty()) {
                                                        item(span = { GridItemSpan(gridColumns) }) {
                                                            val q = searchQuery.trim()
                                                            Column(
                                                                modifier = Modifier
                                                                    .fillMaxWidth()
                                                                    .clip(RoundedCornerShape(10.dp))
                                                                    .background(surface)
                                                                    .border(1.dp, border, RoundedCornerShape(10.dp))
                                                                    .padding(16.dp),
                                                                verticalArrangement = Arrangement.spacedBy(10.dp),
                                                            ) {
                                                                Text(
                                                                    text = s.noMatchInstalled,
                                                                    color = muted,
                                                                    fontSize = 13.sp,
                                                                )
                                                                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                                                    Button(
                                                                        onClick = { libraryTab = "full" },
                                                                        colors = ButtonDefaults.buttonColors(containerColor = playGreen, contentColor = Color.White),
                                                                        shape = RoundedCornerShape(8.dp),
                                                                    ) {
                                                                        Text(s.searchSteamStoreBtn, fontSize = 12.sp, fontWeight = FontWeight.Bold)
                                                                    }
                                                                    if (q.isNotEmpty()) {
                                                                        OutlinedButton(
                                                                            onClick = { openHizSearch(ctx, q) },
                                                                            shape = RoundedCornerShape(8.dp),
                                                                        ) {
                                                                            Text("HizSearch", color = Color.White, fontSize = 12.sp)
                                                                        }
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    } else {
                                                        items(filteredGames) { game ->
                                                            XboxGameTile(
                                                                game = game,
                                                                localBitmap = localArt[game.id],
                                                                surface = surface,
                                                                border = border,
                                                                accent = accent,
                                                                onClick = {
                                                                    activeGame = game
                                                                    view = ConsoleView.GAME_DETAIL
                                                                },
                                                            )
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
                                                        .widthIn(max = 520.dp)
                                                        .clip(RoundedCornerShape(12.dp))
                                                        .background(surface)
                                                        .border(1.dp, border, RoundedCornerShape(12.dp))
                                                        .padding(22.dp),
                                                    verticalArrangement = Arrangement.spacedBy(12.dp),
                                                ) {
                                                    Text(s.remoteDesktopTitle, color = Color.White, fontSize = 20.sp, fontWeight = FontWeight.Bold)
                                                    Text(
                                                        text = if (isOnline) {
                                                            "${hostName.ifBlank { "PC" }} ($connectionPath) · ${negotiatedW}x${negotiatedH} · ${effectiveFpsCap}Hz"
                                                        } else {
                                                            s.waitingDesktopDesc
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
                                                            containerColor = playGreen,
                                                            contentColor = Color.White,
                                                        ),
                                                        shape = RoundedCornerShape(8.dp),
                                                    ) {
                                                        Text(s.playDesktop, fontSize = 15.sp, fontWeight = FontWeight.Bold)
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
                                                MoonlightSettingsSection(
                                                    settings = mlSettings,
                                                    onChange = { updateSettings(it) },
                                                    onResetDefaults = {
                                                        updateSettings(
                                                            MoonlightSettingsState(
                                                                fpsPreset = when {
                                                                    panelHzInt >= 120 -> "120"
                                                                    panelHzInt >= 90 -> "90"
                                                                    else -> "60"
                                                                },
                                                                customFps = panelHzInt.coerceIn(30, 120).toString(),
                                                                showOnScreenControls = !hasPhysicalGamepad,
                                                            ),
                                                        )
                                                    },
                                                    onOpenLayoutEditor = { editingControllerLayout = true },
                                                    panelHz = panelHzInt,
                                                    decoderCaps = decoderCaps,
                                                    detectedGamepadCount = detectedGamepads.size,
                                                    surface = surface,
                                                    surfaceElevated = surfaceElevated,
                                                    border = border,
                                                    playGreen = playGreen,
                                                    accent = accent,
                                                    muted = muted,
                                                )

                                                Column(
                                                    modifier = Modifier
                                                        .fillMaxWidth()
                                                        .clip(RoundedCornerShape(12.dp))
                                                        .background(surface)
                                                        .border(1.dp, border, RoundedCornerShape(12.dp))
                                                        .padding(16.dp),
                                                    verticalArrangement = Arrangement.spacedBy(10.dp),
                                                ) {
                                                    Text("Default Launch Mode", color = Color.White, fontSize = 16.sp, fontWeight = FontWeight.Bold)
                                                    MobileLaunchMode.entries.forEach { mode ->
                                                        val active = selectedMode == mode
                                                        Box(
                                                            modifier = Modifier
                                                                .fillMaxWidth()
                                                                .heightIn(min = 46.dp)
                                                                .clip(RoundedCornerShape(8.dp))
                                                                .background(if (active) playGreen.copy(alpha = 0.25f) else surfaceElevated)
                                                                .border(1.dp, if (active) accent else border, RoundedCornerShape(8.dp))
                                                                .clickable { selectedMode = mode }
                                                                .padding(horizontal = 14.dp, vertical = 11.dp),
                                                        ) {
                                                            Text(mode.label, color = if (active) accent else Color.White, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
                                                        }
                                                    }
                                                }

                                                Column(
                                                    modifier = Modifier
                                                        .fillMaxWidth()
                                                        .clip(RoundedCornerShape(12.dp))
                                                        .background(surface)
                                                        .border(1.dp, border, RoundedCornerShape(12.dp))
                                                        .padding(16.dp),
                                                    verticalArrangement = Arrangement.spacedBy(10.dp),
                                                ) {
                                                    Text("Paired PC Host", color = Color.White, fontSize = 16.sp, fontWeight = FontWeight.Bold)
                                                    Text(
                                                        text = if (ticketInput.isNotBlank()) hostStatus else "No PC paired yet.",
                                                        color = muted,
                                                        fontSize = 12.sp,
                                                    )
                                                    Button(
                                                        onClick = { view = ConsoleView.QR_SCANNER },
                                                        modifier = Modifier.fillMaxWidth().height(46.dp),
                                                        colors = ButtonDefaults.buttonColors(containerColor = playGreen, contentColor = Color.White),
                                                        shape = RoundedCornerShape(8.dp),
                                                    ) {
                                                        Text("Scan PC QR Code", fontWeight = FontWeight.Bold)
                                                    }
                                                    OutlinedButton(
                                                        onClick = { showPairDialog = true },
                                                        modifier = Modifier.fillMaxWidth().height(46.dp),
                                                        shape = RoundedCornerShape(8.dp),
                                                    ) {
                                                        Text("Paste Ticket URI / Forget PC", color = Color.White)
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    }
                                }
                            }
                        }
                    }

                    if (isWide) {
                        // Landscape / Tablet: Full-bleed Left Sidebar Rail (no black cutout gap) + PC Host Avatar
                        Row(modifier = Modifier.fillMaxSize()) {
                            Column(
                                modifier = Modifier
                                    .width(232.dp)
                                    .fillMaxHeight()
                                    .background(sidebarBg)
                                    .border(1.dp, border)
                                    .displayCutoutPadding()
                                    .statusBarsPadding()
                                    .navigationBarsPadding()
                                    .padding(12.dp),
                                verticalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                val badgeColor = runCatching {
                                    Color(android.graphics.Color.parseColor(profileColorHex))
                                }.getOrDefault(playGreen)
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .height(50.dp)
                                        .padding(horizontal = 4.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                ) {
                                    PcHostAvatarButton(
                                        isOnline = isOnline,
                                        accent = accent,
                                        surface = surface,
                                        border = border,
                                        bg = sidebarBg,
                                        onClick = { showPairDialog = true },
                                    )
                                    Box(
                                        modifier = Modifier
                                            .size(36.dp)
                                            .clip(CircleShape)
                                            .background(badgeColor)
                                            .border(1.5.dp, Color.White.copy(alpha = 0.45f), CircleShape)
                                            .clickable {
                                                draftProfileName = profileName
                                                showProfileDialog = true
                                            },
                                        contentAlignment = Alignment.Center,
                                    ) {
                                        val bmp = profileAvatarBitmap
                                        if (bmp != null) {
                                            androidx.compose.foundation.Image(
                                                bitmap = bmp.asImageBitmap(),
                                                contentDescription = "Profile",
                                                modifier = Modifier.fillMaxSize(),
                                                contentScale = androidx.compose.ui.layout.ContentScale.Crop,
                                            )
                                        }
                                    }
                                    Column(
                                        modifier = Modifier
                                            .weight(1f)
                                            .clickable { showPairDialog = true },
                                    ) {
                                        if (profileName.isNotBlank()) {
                                            Text(
                                                text = profileName,
                                                color = Color.White,
                                                fontSize = 13.sp,
                                                fontWeight = FontWeight.Bold,
                                                maxLines = 1,
                                                overflow = TextOverflow.Ellipsis,
                                            )
                                        }
                                        Text(
                                            text = if (isOnline) hostName.ifBlank { s.pcOnline } else s.offline,
                                            color = if (isOnline) accent else muted,
                                            fontSize = 11.sp,
                                            fontWeight = FontWeight.SemiBold,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                    }
                                }

                                Spacer(modifier = Modifier.height(6.dp))
                                MainTab.entries.forEach { tab ->
                                    val active = activeTab == tab
                                    Row(
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .height(44.dp)
                                            .clip(RoundedCornerShape(8.dp))
                                            .background(if (active) surfaceElevated else Color.Transparent)
                                            .clickable { activeTab = tab }
                                            .padding(horizontal = 12.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                    ) {
                                        Text(
                                            text = tabLabel(tab),
                                            color = if (active) Color.White else muted,
                                            fontSize = 14.sp,
                                            fontWeight = if (active) FontWeight.Bold else FontWeight.Medium,
                                        )
                                    }
                                }

                                val sideRecents = recentIds.mapNotNull { id -> games.find { it.id == id } }.ifEmpty { games.take(3) }
                                if (sideRecents.isNotEmpty()) {
                                    Spacer(modifier = Modifier.height(10.dp))
                                    Text(s.recents, color = Color(0xFFD7DBE5), fontSize = 12.sp, fontWeight = FontWeight.Bold, modifier = Modifier.padding(horizontal = 8.dp))
                                    sideRecents.take(3).forEach { rg ->
                                        Row(
                                            modifier = Modifier
                                                .fillMaxWidth()
                                                .height(48.dp)
                                                .clip(RoundedCornerShape(8.dp))
                                                .background(surface)
                                                .clickable {
                                                    activeGame = rg
                                                    view = ConsoleView.GAME_DETAIL
                                                }
                                                .padding(6.dp),
                                            verticalAlignment = Alignment.CenterVertically,
                                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                                        ) {
                                            Box(modifier = Modifier.size(34.dp).clip(RoundedCornerShape(6.dp)).background(surfaceElevated)) {
                                                GameArtwork(rg.title, rg.appId, localArt[rg.id], isHero = false, modifier = Modifier.fillMaxSize())
                                            }
                                            Text(rg.title, color = Color.White, fontSize = 12.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                        }
                                    }
                                }
                            }
                            mainContent(Modifier.weight(1f).fillMaxHeight())
                        }
                    } else {
                        // Portrait: Floating Translucent Pill Bottom Bar (press-hold translucent preview, opens on release)
                        Box(modifier = Modifier.fillMaxSize()) {
                            mainContent(Modifier.fillMaxSize().padding(bottom = 80.dp))
                            FloatingPillBottomBar(
                                tabs = listOf(
                                    0 to tabLabel(MainTab.HOME),
                                    1 to tabLabel(MainTab.LIBRARY),
                                    2 to tabLabel(MainTab.DESKTOP),
                                    3 to tabLabel(MainTab.SETTINGS),
                                ),
                                activeIndex = MainTab.entries.indexOf(activeTab).coerceAtLeast(0),
                                playGreen = playGreen,
                                accent = accent,
                                border = border,
                                onSelectIndex = { idx ->
                                    MainTab.entries.getOrNull(idx)?.let { activeTab = it }
                                },
                                modifier = Modifier
                                    .align(Alignment.BottomCenter)
                                    .navigationBarsPadding(),
                            )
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
                    Box(
                        modifier = Modifier
                            .fillMaxSize()
                            .background(bg)
                            .displayCutoutPadding()
                            .statusBarsPadding()
                            .navigationBarsPadding(),
                    ) {
                        // Full-bleed auto hero banner
                        Box(modifier = Modifier.fillMaxWidth().height(270.dp)) {
                            GameArtwork(
                                title = game.title,
                                appId = game.appId,
                                local = localArt[game.id],
                                isHero = true,
                                modifier = Modifier.fillMaxSize(),
                            )
                            Box(
                                modifier = Modifier
                                    .fillMaxSize()
                                    .background(
                                        Brush.verticalGradient(
                                            listOf(Color(0x44151619), Color(0xBB151619), bg),
                                        ),
                                    ),
                            )
                        }

                        Column(
                            modifier = Modifier
                                .fillMaxSize()
                                .verticalScroll(rememberScrollState())
                                .padding(18.dp),
                            verticalArrangement = Arrangement.spacedBy(16.dp),
                        ) {
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.SpaceBetween,
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Box(
                                    modifier = Modifier
                                        .height(44.dp)
                                        .clip(RoundedCornerShape(999.dp))
                                        .background(Color(0x88151619))
                                        .clickable { view = ConsoleView.MAIN }
                                        .padding(horizontal = 14.dp),
                                    contentAlignment = Alignment.Center,
                                ) {
                                    Text("< ${s.back}", color = Color.White, fontSize = 14.sp, fontWeight = FontWeight.Bold)
                                }
                                Text(game.tag, color = Color(0xFFD7DBE5), fontSize = 12.sp, fontWeight = FontWeight.SemiBold)
                            }

                            Spacer(modifier = Modifier.height(64.dp))

                            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                Text(
                                    text = game.title,
                                    color = Color.White,
                                    fontSize = 28.sp,
                                    fontWeight = FontWeight.ExtraBold,
                                    lineHeight = 32.sp,
                                )
                                Text(
                                    text = "${game.tag} · ${negotiatedW}x${negotiatedH} · ${effectiveFpsCap}fps · ${mlSettings.framePacing.name}",
                                    color = Color(0xFFD7DBE5),
                                    fontSize = 13.sp,
                                )
                            }

                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.spacedBy(10.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Button(
                                    onClick = { launchSelectedGame(game) },
                                    modifier = Modifier.weight(1f).height(50.dp),
                                    colors = ButtonDefaults.buttonColors(containerColor = playGreen, contentColor = Color.White),
                                    shape = RoundedCornerShape(8.dp),
                                ) {
                                    Text(s.play, fontSize = 16.sp, fontWeight = FontWeight.ExtraBold)
                                }
                                Box(
                                    modifier = Modifier
                                        .height(50.dp)
                                        .clip(RoundedCornerShape(8.dp))
                                        .background(surfaceElevated)
                                        .border(1.dp, border, RoundedCornerShape(8.dp))
                                        .clickable {
                                            activeTab = MainTab.SETTINGS
                                            view = ConsoleView.MAIN
                                        }
                                        .padding(horizontal = 16.dp),
                                    contentAlignment = Alignment.Center,
                                ) {
                                    Text(s.tabSettings, color = Color.White, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
                                }
                            }

                            // Game details panel
                            Column(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clip(RoundedCornerShape(12.dp))
                                    .background(surface)
                                    .border(1.dp, border, RoundedCornerShape(12.dp))
                                    .padding(16.dp),
                                verticalArrangement = Arrangement.spacedBy(10.dp),
                            ) {
                                Text(s.launchMode, color = Color.White, fontSize = 15.sp, fontWeight = FontWeight.Bold)
                                MobileLaunchMode.entries.forEach { mode ->
                                    val active = selectedMode == mode
                                    Box(
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .heightIn(min = 46.dp)
                                            .clip(RoundedCornerShape(8.dp))
                                            .background(if (active) playGreen.copy(alpha = 0.25f) else Color(0xFF181A1F))
                                            .border(1.dp, if (active) accent else border, RoundedCornerShape(8.dp))
                                            .clickable { selectedMode = mode }
                                            .padding(horizontal = 14.dp, vertical = 12.dp),
                                    ) {
                                        Text(launchModeLabel(mode), color = if (active) accent else Color.White, fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
                                    }
                                }
                            }

                            Column(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clip(RoundedCornerShape(12.dp))
                                    .background(surface)
                                    .border(1.dp, border, RoundedCornerShape(12.dp))
                                    .padding(16.dp),
                                verticalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                Text("Playable on & Capabilities", color = Color.White, fontSize = 15.sp, fontWeight = FontWeight.Bold)
                                Text(
                                    text = "$connectionPath · Hardware H.264 · ViGEm Xbox 360 Controller",
                                    color = muted,
                                    fontSize = 12.sp,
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
                            Text(s.openStreamNow, fontWeight = FontWeight.Bold)
                        }
                        OutlinedButton(onClick = { closeGame() }) {
                            Text(s.cancel)
                        }
                    }
                }
            }

            ConsoleView.IN_GAME -> {
                Box(modifier = Modifier.fillMaxSize().background(Color.Black)) {
                    AndroidView(
                        modifier = if (mlSettings.stretchToFullscreen) {
                            Modifier.fillMaxSize()
                        } else {
                            Modifier.align(Alignment.Center).aspectRatio(videoAspect)
                        },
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

                    VirtualGamepadOverlay(
                        modifier = Modifier.fillMaxSize(),
                        layout = controllerLayout,
                        onLayoutChanged = { updateControllerLayout(it) },
                        editMode = editingControllerLayout,
                        onExitEditMode = { editingControllerLayout = false },
                        showOnScreenControls = mlSettings.showOnScreenControls,
                        onlyL3R3 = mlSettings.onlyL3R3,
                        showGuideButton = mlSettings.showGuideButton,
                        enableHaptic = mlSettings.onScreenHaptic,
                        swapFaceButtons = mlSettings.swapFaceButtons,
                        deadzonePct = mlSettings.deadzonePct,
                        cameraSensitivity = mlSettings.cameraSensitivity,
                        autoSprintForward = mlSettings.autoSprintForward,
                        sprintLockPopup = mlSettings.sprintLockPopup,
                        autoSprintButton = mlSettings.autoSprintButton,
                        autoSprintBehavior = mlSettings.autoSprintBehavior,
                        strings = s,
                        themePrimary = playGreen,
                        themeAccent = accent,
                        touchscreenAsTrackpad = mlSettings.touchscreenAsTrackpad,
                        remoteDesktopMouseMode = mlSettings.remoteDesktopMouseMode,
                        onGamepadState = onSendOverlayGamepad,
                        onMouseInput = { dx, dy, ax, ay, isAbs, btns, wy ->
                            onSendMouse(dx, dy, ax, ay, isAbs, btns, wy, 0)
                        },
                    )

                    val pacerLabel = when (mlSettings.framePacing) {
                        FramePacingMode.MIN_LATENCY -> "Raw"
                        FramePacingMode.BALANCED -> "Balanced"
                        FramePacingMode.PREFER_SMOOTHNESS_VSYNC -> "VSync"
                        FramePacingMode.CAP_TO_FPS -> "CapFPS"
                    }
                    if (!editingControllerLayout) {
                        TopRightStatsPopup(
                            statsEnabled = mlSettings.showPerfStats,
                            expanded = statsPopupExpanded,
                            telemetry = LiveStreamTelemetry(
                                width = if (liveStreamW > 0) liveStreamW else negotiatedW,
                                height = if (liveStreamH > 0) liveStreamH else negotiatedH,
                                codecLabel = liveCodecLabel,
                                acceptedFps = if (liveAcceptedFps > 0.0) liveAcceptedFps else liveFps.toDouble(),
                                targetFps = effectiveFpsCap,
                                rttMs = if (liveRttExactMs > 0.0) liveRttExactMs else liveRttMs.toDouble(),
                                jitterMs = liveJitterMs,
                                decodeMs = liveDecodeMs,
                                queuedFrames = liveQueuedFrames,
                                droppedFrames = liveDroppedFrames,
                                packetLossPct = livePacketLossPct,
                                frameLossPct = liveFrameLossPct,
                                fecRecoveriesPerSec = liveFecRecPerSec,
                                bitrateKbps = if (mlSettings.autoBitrate) liveBitrateKbps else mlSettings.resolveManualBitrateKbps(),
                                fecPct = liveFecPct,
                                connectionPath = connectionPath,
                                pacerLabel = pacerLabel,
                                fullRange = mlSettings.forceFullRange,
                                hdr = mlSettings.enableHdr,
                            ),
                            warningNote = if (!mlSettings.disableWarnings) statusBannerNote else "",
                            touchControlsOn = mlSettings.showOnScreenControls,
                            strings = s,
                            accent = accent,
                            border = border,
                            onSetStatsEnabled = { enabled ->
                                updateSettings(mlSettings.copy(showPerfStats = enabled))
                                if (!enabled) statsPopupExpanded = false
                            },
                            onToggleExpanded = { statsPopupExpanded = !statsPopupExpanded },
                            onCyclePacer = {
                                val nextMode = when (mlSettings.framePacing) {
                                    FramePacingMode.MIN_LATENCY -> FramePacingMode.BALANCED
                                    FramePacingMode.BALANCED -> FramePacingMode.PREFER_SMOOTHNESS_VSYNC
                                    FramePacingMode.PREFER_SMOOTHNESS_VSYNC -> FramePacingMode.CAP_TO_FPS
                                    FramePacingMode.CAP_TO_FPS -> FramePacingMode.MIN_LATENCY
                                }
                                updateSettings(mlSettings.copy(framePacing = nextMode))
                            },
                            onToggleTouch = {
                                updateSettings(mlSettings.copy(showOnScreenControls = !mlSettings.showOnScreenControls))
                            },
                            onEditLayout = {
                                statsPopupExpanded = false
                                editingControllerLayout = true
                            },
                            onExitStream = { closeGame() },
                            modifier = Modifier.align(Alignment.TopEnd),
                        )
                    }
                }
            }
        }

        // Standalone Full-Screen Landscape Layout Editor when launched from Settings
        if (editingControllerLayout && view != ConsoleView.IN_GAME) {
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .background(Color(0xFF0E1015)),
            ) {
                VirtualGamepadOverlay(
                    modifier = Modifier.fillMaxSize(),
                    layout = controllerLayout,
                    onLayoutChanged = { updateControllerLayout(it) },
                    editMode = true,
                    onExitEditMode = { editingControllerLayout = false },
                    showOnScreenControls = true,
                    onlyL3R3 = false,
                    showGuideButton = mlSettings.showGuideButton,
                    enableHaptic = mlSettings.onScreenHaptic,
                    swapFaceButtons = mlSettings.swapFaceButtons,
                    deadzonePct = mlSettings.deadzonePct,
                    cameraSensitivity = mlSettings.cameraSensitivity,
                    autoSprintForward = mlSettings.autoSprintForward,
                    sprintLockPopup = mlSettings.sprintLockPopup,
                    autoSprintButton = mlSettings.autoSprintButton,
                    autoSprintBehavior = mlSettings.autoSprintBehavior,
                    strings = s,
                    themePrimary = playGreen,
                    themeAccent = accent,
                    touchscreenAsTrackpad = false,
                    remoteDesktopMouseMode = false,
                    onGamepadState = {},
                )
            }
        }

        postStreamReport?.let { report ->
            PostStreamLatencyDialog(
                report = report,
                strings = s,
                playGreen = playGreen,
                accent = accent,
                surface = surface,
                border = border,
                onDismiss = { postStreamReport = null },
            )
        }

        if (showPairDialog) {
            AlertDialog(
                onDismissRequest = { showPairDialog = false },
                title = { Text(s.pairWithPc) },
                text = {
                    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                        OutlinedTextField(
                            value = ticketInput,
                            onValueChange = { ticketInput = it },
                            label = { Text(s.pasteUriLabel) },
                            maxLines = 4,
                        )
                        OutlinedButton(
                            onClick = {
                                showPairDialog = false
                                view = ConsoleView.QR_SCANNER
                            },
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Text(s.orScanQr)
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
                                    hostStatus = s.notPaired
                                    connectionPath = s.offline
                                    games.clear()
                                    showPairDialog = false
                                },
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                Text(s.forgetSavedPc, color = Color(0xFFEF4444))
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
                        Text(s.connectBtn)
                    }
                },
                dismissButton = {
                    TextButton(onClick = { showPairDialog = false }) {
                        Text(s.cancel)
                    }
                },
            )
        }

        if (showAddDialog) {
            AlertDialog(
                onDismissRequest = { showAddDialog = false },
                title = { Text(s.addCustomGame) },
                text = {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        OutlinedTextField(
                            value = newGameTitle,
                            onValueChange = { newGameTitle = it },
                            label = { Text(s.gameTitle) },
                            singleLine = true,
                        )
                        OutlinedTextField(
                            value = newGameExe,
                            onValueChange = { newGameExe = it },
                            label = { Text(s.hostExePath) },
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
                        Text(s.add)
                    }
                },
                dismissButton = {
                    TextButton(onClick = { showAddDialog = false }) {
                        Text(s.cancel)
                    }
                },
            )
        }

        if (showProfileDialog) {
            val paletteChoices = listOf("#2563EB", "#0E7C5A", "#7C3AED", "#0891B2", "#DC2626", "#D97706")
            AlertDialog(
                onDismissRequest = { showProfileDialog = false },
                title = { Text(s.customProfile) },
                text = {
                    Column(
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                    ) {
                        val badgeColor = runCatching {
                            Color(android.graphics.Color.parseColor(profileColorHex))
                        }.getOrDefault(playGreen)
                        Box(
                            modifier = Modifier
                                .size(76.dp)
                                .clip(CircleShape)
                                .background(badgeColor)
                                .border(2.dp, Color.White.copy(alpha = 0.7f), CircleShape)
                                .clickable { avatarPicker.launch("image/*") },
                            contentAlignment = Alignment.Center,
                        ) {
                                val bmp = profileAvatarBitmap
                                if (bmp != null) {
                                    androidx.compose.foundation.Image(
                                        bitmap = bmp.asImageBitmap(),
                                        contentDescription = "Profile photo",
                                        modifier = Modifier.fillMaxSize(),
                                        contentScale = androidx.compose.ui.layout.ContentScale.Crop,
                                    )
                                }
                            }
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            OutlinedButton(onClick = { avatarPicker.launch("image/*") }) {
                                Text(s.choosePhoto)
                            }
                            if (profileAvatarBitmap != null) {
                                TextButton(onClick = {
                                    runCatching { java.io.File(ctx.filesDir, "profile_avatar.jpg").delete() }
                                    profileAvatarBitmap = null
                                }) {
                                    Text(s.remove, color = Color(0xFFEF4444))
                                }
                            }
                        }
                        OutlinedTextField(
                            value = draftProfileName,
                            onValueChange = { draftProfileName = it.take(24) },
                            label = { Text(s.displayName) },
                            singleLine = true,
                            modifier = Modifier.fillMaxWidth(),
                        )
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            paletteChoices.forEach { hex ->
                                val c = Color(android.graphics.Color.parseColor(hex))
                                Box(
                                    modifier = Modifier
                                        .size(32.dp)
                                        .clip(CircleShape)
                                        .background(c)
                                        .border(
                                            width = if (profileColorHex == hex) 2.5.dp else 1.dp,
                                            color = if (profileColorHex == hex) Color.White else Color.Transparent,
                                            shape = CircleShape,
                                        )
                                        .clickable { profileColorHex = hex },
                                )
                            }
                        }
                    }
                },
                confirmButton = {
                    Button(
                        onClick = {
                            val cleaned = draftProfileName.trim()
                            profileName = cleaned
                            profilePrefs.edit()
                                .putString("profile_name", cleaned)
                                .putString("profile_color", profileColorHex)
                                .apply()
                            showProfileDialog = false
                        },
                        colors = ButtonDefaults.buttonColors(containerColor = playGreen, contentColor = Color.White),
                    ) {
                        Text(s.save)
                    }
                },
                dismissButton = {
                    TextButton(onClick = { showProfileDialog = false }) {
                        Text(s.cancel)
                    }
                },
            )
        }

        downloadStoreGame?.let { storeGame ->
            AlertDialog(
                onDismissRequest = { downloadStoreGame = null },
                title = { Text(storeGame.title) },
                text = {
                    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                        Box(
                            modifier = Modifier
                                .fillMaxWidth()
                                .height(140.dp)
                                .clip(RoundedCornerShape(10.dp))
                                .background(surface),
                        ) {
                            GameArtwork(
                                title = storeGame.title,
                                appId = storeGame.appId,
                                local = null,
                                isHero = true,
                                modifier = Modifier.fillMaxSize(),
                            )
                        }
                        Text(
                            text = s.chooseDownloadWay,
                            color = muted,
                            fontSize = 13.sp,
                        )
                        Button(
                            onClick = {
                                if (nativeLoaded && sessionHandle != 0L && storeGame.appId.isNotBlank()) {
                                    VoyagerBridge.nativeInstallSteamGame(sessionHandle, storeGame.appId)
                                }
                                downloadStoreGame = null
                            },
                            enabled = isOnline && sessionHandle != 0L && storeGame.appId.isNotBlank(),
                            modifier = Modifier.fillMaxWidth().height(46.dp),
                            colors = ButtonDefaults.buttonColors(containerColor = playGreen, contentColor = Color.White),
                            shape = RoundedCornerShape(8.dp),
                        ) {
                            Text(s.installSteamOnPc, fontWeight = FontWeight.Bold)
                        }
                        OutlinedButton(
                            onClick = {
                                openHizSearch(ctx, storeGame.title)
                                downloadStoreGame = null
                            },
                            modifier = Modifier.fillMaxWidth().height(46.dp),
                            shape = RoundedCornerShape(8.dp),
                        ) {
                            Text(s.searchOnHizSearch)
                        }
                    }
                },
                confirmButton = {},
                dismissButton = {
                    TextButton(onClick = { downloadStoreGame = null }) {
                        Text(s.close)
                    }
                },
            )
        }
    }
}

@Composable
private fun XboxGameTile(
    game: LibraryGameCard,
    localBitmap: android.graphics.Bitmap?,
    surface: Color,
    border: Color,
    accent: Color,
    onClick: () -> Unit,
) {
    val _unusedAccent = accent
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .aspectRatio(1f)
            .clip(RoundedCornerShape(10.dp))
            .background(
                Brush.linearGradient(
                    listOf(Color(0xFF21252E), surface, Color(0xFF17191F)),
                ),
            )
            .border(1.dp, border, RoundedCornerShape(10.dp))
            .clickable(onClick = onClick),
    ) {
        GameArtwork(
            title = game.title,
            appId = game.appId,
            local = localBitmap,
            isHero = false,
            fallbackUrl = game.fallbackImageUrl,
            modifier = Modifier.fillMaxSize(),
        )
        Box(
            modifier = Modifier
                .align(Alignment.BottomCenter)
                .fillMaxWidth()
                .height(68.dp)
                .background(
                    Brush.verticalGradient(
                        listOf(Color.Transparent, Color(0xD9000000)),
                    ),
                ),
        )
        Column(
            modifier = Modifier
                .align(Alignment.BottomStart)
                .fillMaxWidth()
                .padding(horizontal = 10.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(3.dp),
        ) {
            Text(
                text = game.title,
                color = Color.White,
                fontSize = 13.sp,
                fontWeight = FontWeight.Bold,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Box(
                    modifier = Modifier
                        .size(14.dp)
                        .clip(CircleShape)
                        .background(Color.White),
                    contentAlignment = Alignment.Center,
                ) {
                    Text("✓", color = Color(0xFF151619), fontSize = 9.sp, fontWeight = FontWeight.ExtraBold)
                }
                Box(
                    modifier = Modifier
                        .clip(RoundedCornerShape(4.dp))
                        .background(Color(0x88000000))
                        .padding(horizontal = 6.dp, vertical = 2.dp),
                ) {
                    Text(game.tag, color = Color(0xFFE2E5ED), fontSize = 10.sp, fontWeight = FontWeight.SemiBold)
                }
            }
        }
    }
}

private fun openHizSearch(context: Context, query: String) {
    val q = java.net.URLEncoder.encode(query.trim(), "UTF-8").replace("+", "%20")
    val intent = android.content.Intent(
        android.content.Intent.ACTION_VIEW,
        android.net.Uri.parse("https://hizsearch.pages.dev/?q=$q"),
    )
    runCatching { context.startActivity(intent) }
}

private fun searchSteamStoreCatalog(query: String): List<LibraryGameCard> = runCatching {
    val q = java.net.URLEncoder.encode(query.trim(), "UTF-8")
    val c = java.net.URL("https://store.steampowered.com/api/storesearch/?term=$q&l=english&cc=US").openConnection()
    c.connectTimeout = 4000
    c.readTimeout = 5000
    val body = c.getInputStream().bufferedReader().use { it.readText() }
    val items = JSONObject(body).optJSONArray("items") ?: return@runCatching emptyList()
    buildList {
        for (i in 0 until minOf(items.length(), 15)) {
            val obj = items.getJSONObject(i)
            val appId = obj.optInt("id", 0)
            val name = obj.optString("name")
            val tinyImg = obj.optString("tiny_image", "")
            if (appId > 0 && name.isNotBlank()) {
                add(
                    LibraryGameCard(
                        id = "store-$appId",
                        title = name,
                        tag = "Download",
                        launchTarget = "steam://install/$appId",
                        appId = appId.toString(),
                        fallbackImageUrl = tinyImg,
                    ),
                )
            }
        }
    }
}.getOrDefault(emptyList())

private val artworkCache = android.util.LruCache<String, android.graphics.Bitmap>(36)
private val steamLookupCache = java.util.concurrent.ConcurrentHashMap<String, String>()

private fun fetchBitmapUrl(url: String): android.graphics.Bitmap? = runCatching {
    val c = java.net.URL(url).openConnection()
    c.connectTimeout = 3000
    c.readTimeout = 4000
    c.getInputStream().use { android.graphics.BitmapFactory.decodeStream(it) }
}.getOrNull()

private fun lookupSteamAppIdByTitle(title: String): String {
    val clean = title.trim()
    if (clean.length < 2) return ""
    steamLookupCache[clean.lowercase()]?.let { return it }
    val found = runCatching {
        val q = java.net.URLEncoder.encode(clean, "UTF-8")
        val c = java.net.URL("https://store.steampowered.com/api/storesearch/?term=$q&l=english&cc=US").openConnection()
        c.connectTimeout = 3000
        c.readTimeout = 4000
        val body = c.getInputStream().bufferedReader().use { it.readText() }
        val items = JSONObject(body).optJSONArray("items")
        if (items != null && items.length() > 0) items.getJSONObject(0).optInt("id", 0).takeIf { it > 0 }?.toString() ?: "" else ""
    }.getOrDefault("")
    steamLookupCache[clean.lowercase()] = found
    return found
}

@Composable
private fun GameArtwork(
    title: String,
    appId: String,
    local: android.graphics.Bitmap?,
    isHero: Boolean,
    modifier: Modifier,
    fallbackUrl: String = "",
) {
    val cacheKey = "${if (isHero) "hero" else "cover"}:${appId.ifBlank { title.lowercase() }}"
    val bitmap by produceState<android.graphics.Bitmap?>(artworkCache.get(cacheKey), cacheKey, local) {
        val cached = artworkCache.get(cacheKey)
        if (cached != null) {
            value = cached
            return@produceState
        }
        val resolved = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
            val id = if (appId.matches(Regex("[0-9]+"))) appId else lookupSteamAppIdByTitle(title)
            val candidates = buildList {
                if (id.isNotEmpty()) {
                    if (isHero) {
                        add("https://cdn.akamai.steamstatic.com/steam/apps/$id/library_hero.jpg")
                        add("https://cdn.akamai.steamstatic.com/steam/apps/$id/header.jpg")
                    } else {
                        add("https://cdn.akamai.steamstatic.com/steam/apps/$id/library_600x900_2x.jpg")
                        add("https://cdn.akamai.steamstatic.com/steam/apps/$id/header.jpg")
                    }
                }
                if (fallbackUrl.isNotBlank()) add(fallbackUrl)
            }
            var bmp: android.graphics.Bitmap? = null
            for (u in candidates) {
                bmp = fetchBitmapUrl(u)
                if (bmp != null) break
            }
            bmp?.also { artworkCache.put(cacheKey, it) }
        }
        value = resolved ?: local
    }
    val displayBmp = bitmap ?: local
    displayBmp?.let {
        androidx.compose.foundation.Image(
            bitmap = it.asImageBitmap(),
            contentDescription = null,
            modifier = modifier,
            contentScale = androidx.compose.ui.layout.ContentScale.Crop,
        )
    }
}
