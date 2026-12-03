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
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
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

private data class LibraryGameCard(
    val id: String,
    val title: String,
    val tag: String,
    val launchTarget: String,
    val appId: String = "",
    val fallbackImageUrl: String = "",
)

class MainActivity : ComponentActivity() {
    private var forwardGamepad = false
    private var moveMenuTab: ((Int) -> Boolean)? = null
    private var menuDirection = 0
    private var nextMenuMove = 0L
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

    private fun sendKeyboardToHost(text: String, vkCode: Int, modifiers: Int) {
        val h = nativeHandle
        if (nativeLoadedFlag && h != 0L) {
            VoyagerBridge.nativeSendKeyboard(h, text, vkCode, modifiers)
        }
    }

    private fun applyGamepadConfig(
        config: GamepadConfig,
        inGame: Boolean,
        activeController: android.view.InputDevice?,
        allowDesktopPointer: Boolean = false,
    ) {
        gamepadHandler?.close()
        sensorHelper?.close()
        forwardGamepad = inGame
        val handler = GamepadHandler(
            config = config,
            onMouseDelta = if (inGame && allowDesktopPointer) {
                { dx, dy, wheelY, buttonsMask ->
                    sendMouseToHost(dx, dy, 0, 0, false, buttonsMask, wheelY, 0)
                }
            } else null,
            onInputChanged = { state ->
                physicalGamepadState = state
                sendCombinedGamepadToHost()
            },
        )
        gamepadHandler = handler
        val sensors = ControllerSensorHelper(
            this,
            config,
            displayRotation = { window.decorView.display?.rotation ?: android.view.Surface.ROTATION_0 },
        ) { yaw, pitch, _ ->
            handler.applyGyro(yaw, pitch)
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
                onSendKeyboard = { text, vkCode, modifiers ->
                    sendKeyboardToHost(text, vkCode, modifiers)
                },
                onUpdateGamepadConfig = { cfg, inGame, dev, allowDesktopPointer ->
                    applyGamepadConfig(cfg, inGame, dev, allowDesktopPointer)
                },
                onMenuNavigation = { moveMenuTab = it },
                onGamepadRumble = { low, high ->
                    gamepadHandler?.onGamepadRumble(this@MainActivity, low, high)
                },
                onHandleChanged = { nativeHandle = it },
                runOnUi = { block -> runOnUiThread(block) },
            )
        }
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (forwardGamepad) {
            if (gamepadHandler?.handleKeyEvent(event) == true) return true
        } else if (event.isFromSource(android.view.InputDevice.SOURCE_GAMEPAD) ||
            event.device?.supportsSource(android.view.InputDevice.SOURCE_GAMEPAD) == true
        ) {
            when (event.keyCode) {
                KeyEvent.KEYCODE_BUTTON_A -> return super.dispatchKeyEvent(
                    KeyEvent(event.downTime, event.eventTime, event.action, KeyEvent.KEYCODE_DPAD_CENTER, event.repeatCount),
                )
                KeyEvent.KEYCODE_BUTTON_B -> {
                    if (event.action == KeyEvent.ACTION_UP && !event.isCanceled) onBackPressedDispatcher.onBackPressed()
                    return true
                }
                KeyEvent.KEYCODE_BUTTON_L1, KeyEvent.KEYCODE_BUTTON_R1 -> {
                    val delta = if (event.keyCode == KeyEvent.KEYCODE_BUTTON_L1) -1 else 1
                    if (event.action == KeyEvent.ACTION_UP && moveMenuTab?.invoke(delta) == true) return true
                }
            }
        }
        return super.dispatchKeyEvent(event)
    }

    override fun dispatchGenericMotionEvent(event: MotionEvent): Boolean {
        if (forwardGamepad) {
            if (gamepadHandler?.handleMotionEvent(event) == true) return true
        } else if (event.isFromSource(android.view.InputDevice.SOURCE_JOYSTICK)) {
            val hatX = event.getAxisValue(MotionEvent.AXIS_HAT_X)
            val hatY = event.getAxisValue(MotionEvent.AXIS_HAT_Y)
            val x = if (hatX != 0f) hatX else event.getAxisValue(MotionEvent.AXIS_X)
            val y = if (hatY != 0f) hatY else event.getAxisValue(MotionEvent.AXIS_Y)
            val direction = when {
                maxOf(kotlin.math.abs(x), kotlin.math.abs(y)) < 0.55f -> 0
                kotlin.math.abs(x) > kotlin.math.abs(y) ->
                    if (x > 0) KeyEvent.KEYCODE_DPAD_RIGHT else KeyEvent.KEYCODE_DPAD_LEFT
                else -> if (y > 0) KeyEvent.KEYCODE_DPAD_DOWN else KeyEvent.KEYCODE_DPAD_UP
            }
            if (direction != 0 && (direction != menuDirection || event.eventTime >= nextMenuMove)) {
                super.dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, direction))
                super.dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_UP, direction))
                nextMenuMove = event.eventTime + if (direction == menuDirection) 135 else 290
            }
            menuDirection = direction
            return true
        }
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
    onSendKeyboard: (String, Int, Int) -> Unit,
    onUpdateGamepadConfig: (GamepadConfig, Boolean, android.view.InputDevice?, Boolean) -> Unit,
    onGamepadRumble: (Int, Int) -> Unit,
    onMenuNavigation: (((Int) -> Boolean)?) -> Unit,
    onHandleChanged: (Long) -> Unit,
    runOnUi: (() -> Unit) -> Unit,
) {
    val panelHzInt = displayRefreshHz.roundToInt().coerceIn(30, 240)
    var view by remember { mutableStateOf(ConsoleView.MAIN) }
    var activeTab by remember { mutableStateOf(MainTab.HOME) }
    var isTouchMouseMode by remember { mutableStateOf(false) }
    var hostCursorIsTextInput by remember { mutableStateOf(false) }
    var keyboardPopupOpen by remember { mutableStateOf(false) }
    val uiScope = rememberCoroutineScope()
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
    var layoutProfile by remember { mutableIntStateOf(profilePrefs.getInt("controller_layout_profile", 0).coerceIn(0, 2)) }
    var controllerLayout by remember {
        mutableStateOf(ControllerLayoutState.load(profilePrefs, layoutProfile))
    }
    fun updateControllerLayout(next: ControllerLayoutState) {
        controllerLayout = next
        next.save(profilePrefs, layoutProfile)
    }
    fun switchLayoutProfile() {
        layoutProfile = (layoutProfile + 1) % 3
        profilePrefs.edit().putInt("controller_layout_profile", layoutProfile).apply()
        controllerLayout = ControllerLayoutState.load(profilePrefs, layoutProfile)
    }
    var editingControllerLayout by remember { mutableStateOf(false) }
    var pauseOpen by remember { mutableStateOf(false) }
    var settingsCategory by remember { mutableIntStateOf(0) }
    DisposableEffect(Unit) {
        onMenuNavigation { delta ->
            if (view != ConsoleView.MAIN || editingControllerLayout) false
            else {
                if (activeTab == MainTab.SETTINGS && (delta > 0 && settingsCategory < 6 || delta < 0 && settingsCategory > 0)) {
                    settingsCategory += delta
                } else {
                    activeTab = MainTab.entries[(activeTab.ordinal + delta).mod(MainTab.entries.size)]
                }
                true
            }
        }
        onDispose { onMenuNavigation(null) }
    }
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

    var activeGame by remember { mutableStateOf<LibraryGameCard?>(null) }
    val allowDesktopPointer = view == ConsoleView.IN_GAME && isTouchMouseMode
    val gamepadConfig = mlSettings.toGamepadConfig()
    LaunchedEffect(gamepadConfig, view, detectedGamepads, pauseOpen, editingControllerLayout, keyboardPopupOpen, isTouchMouseMode, allowDesktopPointer) {
        onUpdateGamepadConfig(
            gamepadConfig,
            view == ConsoleView.IN_GAME && !pauseOpen && !editingControllerLayout && !keyboardPopupOpen && !isTouchMouseMode,
            detectedGamepads.firstOrNull(),
            allowDesktopPointer,
        )
    }

    val localArt = remember { mutableStateMapOf<String, android.graphics.Bitmap>() }
    val recentIds = remember { mutableStateListOf<String>() }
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
    var profileColorHex by remember { mutableStateOf(profilePrefs.getString("profile_color", null) ?: DEFAULT_AVATAR_COLOR) }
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
    var liveRenderedFps by remember { mutableDoubleStateOf(0.0) }
    var liveDecodeMs by remember { mutableDoubleStateOf(0.0) }
    var liveQueuedFrames by remember { mutableIntStateOf(0) }
    var liveDroppedFrames by remember { mutableLongStateOf(0L) }
    var showInGameStats by remember { mutableStateOf(false) }
    var postStreamReport by remember { mutableStateOf<PostStreamLatencyReport?>(null) }
    var sessionStartedMs by remember { mutableLongStateOf(0L) }
    var sessionRttSum by remember { mutableDoubleStateOf(0.0) }
    var sessionJitterSum by remember { mutableDoubleStateOf(0.0) }
    var sessionLossSum by remember { mutableDoubleStateOf(0.0) }
    var sessionFpsSum by remember { mutableDoubleStateOf(0.0) }
    var sessionSamples by remember { mutableIntStateOf(0) }
    var splashStatus by remember { mutableStateOf("Starting game on PC...") }

    LaunchedEffect(view) {
        if (view == ConsoleView.IN_GAME) {
            var previousFrames = videoDecoder.snapshotStats().renderedFrames
            var previousTime = System.nanoTime()
            while (true) {
                kotlinx.coroutines.delay(500)
                val snap = videoDecoder.snapshotStats()
                val now = System.nanoTime()
                liveRenderedFps = (snap.renderedFrames - previousFrames).coerceAtLeast(0L) *
                    1_000_000_000.0 / (now - previousTime).coerceAtLeast(1L)
                previousFrames = snap.renderedFrames
                previousTime = now
                liveDecodeMs = snap.decodeMs
                liveQueuedFrames = snap.queuedFrames
                liveDroppedFrames = snap.droppedFrames
            }
        }
    }

    val games = remember { mutableStateListOf<LibraryGameCard>() }

    val activeTheme = resolveVoyagerTheme(mlSettings.themeId)
    val bg = Color(0xFF080E1A)
    val sidebarBg = lerp(Color(0xFF0E1623), activeTheme.primary, 0.07f)
    val surface = lerp(Color(0xFF121C2B), activeTheme.primary, 0.08f)
    val surfaceElevated = lerp(Color(0xFF1C293B), activeTheme.primary, 0.12f)
    val border = lerp(Color(0xFF26364B), activeTheme.accent, 0.11f)
    val playGreen = activeTheme.primary
    val accent = activeTheme.accent
    val accentInk = activeTheme.onAccent
    val muted = Color(0xFF9FAFC6)
    var dashboardVisible by remember { mutableStateOf(false) }
    val dashboardReveal by animateFloatAsState(
        targetValue = if (dashboardVisible) 1f else 0f,
        animationSpec = tween(260, easing = FastOutSlowInEasing),
        label = "dashboardReveal",
    )
    LaunchedEffect(Unit) { dashboardVisible = true }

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
        liveRenderedFps = 0.0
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
        showInGameStats = mlSettings.showPerfStats
        pauseOpen = false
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
            mlSettings.surroundChannels,
        )
    }

    var launchId by remember { mutableStateOf<String?>(null) }
    fun closeGame() {
        val wasInGame = view == ConsoleView.IN_GAME
        val snapBeforeStop = videoDecoder.snapshotStats()
        launchId = null
        pauseOpen = false
        keyboardPopupOpen = false
        hostCursorIsTextInput = false
        showInGameStats = false
        if (nativeLoaded && sessionHandle != 0L) VoyagerBridge.nativeStopStream(sessionHandle)
        view = ConsoleView.MAIN
        audioPlayer.release()
        if (wasInGame && mlSettings.showPostStreamLatency && sessionStartedMs > 0L) {
            val durationMs = (System.currentTimeMillis() - sessionStartedMs).coerceAtLeast(1000L)
            val samples = sessionSamples.coerceAtLeast(1)
            val avgRtt = if (sessionSamples > 0) sessionRttSum / samples else liveRttExactMs
            val avgJitter = if (sessionSamples > 0) sessionJitterSum / samples else liveJitterMs
            val avgLoss = if (sessionSamples > 0) sessionLossSum / samples else maxOf(livePacketLossPct, liveFrameLossPct)
            val avgFps = if (sessionSamples > 0) sessionFpsSum / samples else liveAcceptedFps
            val resLabel = if (liveStreamW > 0 && liveStreamH > 0) "${liveStreamW}x${liveStreamH}" else "${negotiatedW}x${negotiatedH}"
            val report = PostStreamLatencyReport(
                title = activeGame?.title ?: "Windows Desktop",
                resolution = resLabel,
                codecLabel = liveCodecLabel,
                connectionPath = connectionPath,
                durationMs = durationMs,
                avgFps = avgFps,
                avgRttMs = avgRtt,
                avgJitterMs = avgJitter,
                avgDecodeMs = snapBeforeStop.decodeMs,
                avgPacketLossPct = avgLoss,
                droppedFrames = snapBeforeStop.droppedFrames,
            )
            videoDecoder.stopCodec { summary ->
                runOnUi {
                    if (view == ConsoleView.MAIN && sessionStartedMs == 0L) {
                        postStreamReport = if (summary == null) report else report.copy(
                            durationMs = summary.durationMs,
                            avgFps = summary.avgFps,
                            avgDecodeMs = summary.avgDecodeMs,
                            droppedFrames = summary.droppedFrames,
                        )
                    }
                }
            }
        } else {
            videoDecoder.stopCodec()
        }
        sessionStartedMs = 0L
    }
    androidx.activity.compose.BackHandler(enabled = editingControllerLayout) { editingControllerLayout = false }
    androidx.activity.compose.BackHandler(enabled = !editingControllerLayout && keyboardPopupOpen) { keyboardPopupOpen = false }
    androidx.activity.compose.BackHandler(enabled = !editingControllerLayout && !keyboardPopupOpen && view == ConsoleView.SPLASH_LOADING) { closeGame() }
    androidx.activity.compose.BackHandler(enabled = !editingControllerLayout && !keyboardPopupOpen && view == ConsoleView.IN_GAME) {
        if (pauseOpen) closeGame() else {
            onSendOverlayGamepad(MobileGamepadState())
            pauseOpen = true
        }
    }
    androidx.activity.compose.BackHandler(enabled = !editingControllerLayout &&
        (view == ConsoleView.GAME_DETAIL || view == ConsoleView.QR_SCANNER || (view == ConsoleView.MAIN && activeTab != MainTab.HOME))
    ) {
        if (view == ConsoleView.MAIN) activeTab = MainTab.HOME else view = ConsoleView.MAIN
    }

    fun launchSelectedGame(game: LibraryGameCard) {
        recentIds.remove(game.id)
        recentIds.add(0, game.id)
        if (recentIds.size > 6) recentIds.removeAt(recentIds.lastIndex)
        launchId = game.id
        activeGame = game
        isTouchMouseMode = false
        keyboardPopupOpen = false
        hostCursorIsTextInput = false
        splashStatus = "Launching ${game.title}..."
        view = ConsoleView.SPLASH_LOADING
        if (nativeLoaded && sessionHandle != 0L) {
            val (width, height) = if (mlSettings.isPhoneDisplayMode()) phoneSize() else 0 to 0
            VoyagerBridge.nativeLaunchGame(sessionHandle, game.id, 2, width, height)
        }
    }

    var pairingGeneration by remember { mutableIntStateOf(0) }

    fun connectWithTicket(uri: String) {
        val cleanUri = uri.trim()
        if (cleanUri.isEmpty()) return
        if (!nativeLoaded) {
            hostStatus = "Native Rust engine missing"
            return
        }
        val generation = ++pairingGeneration
        if (sessionHandle != 0L) {
            VoyagerBridge.nativeStopSession(sessionHandle)
            sessionHandle = 0L
            onHandleChanged(0L)
        }
        hostStatus = "Auto-connecting (LAN + WAN)..."
        connectionPath = "Offline"
        val postToUi = runOnUi
        fun runOnUi(block: () -> Unit) = postToUi {
            if (pairingGeneration == generation) block()
        }
        statusBannerNote = ""
        val deliverRumble = onGamepadRumble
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
                    videoDecoder.setTargetFrameRate(fps, displayRefreshHz)
                }
            }

            override fun onPairingTicketRefreshed(uri: String) {
                runOnUi {
                    onSaveTicket(uri)
                    ticketInput = uri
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
                    if (message.startsWith("Reconnecting")) connectionPath = "Offline"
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
                            pauseOpen = false
                            showInGameStats = false
                            sessionStartedMs = 0L
                            videoDecoder.stopCodec()
                            audioPlayer.release()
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
                            obj.has("WaitingForWindow") && view != ConsoleView.IN_GAME -> {
                                splashStatus = "Waiting for game window..."
                                view = ConsoleView.SPLASH_LOADING
                            }
                            obj.has("InGame") && view != ConsoleView.IN_GAME -> {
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

            override fun onAudioPcmChannels(samples: ShortArray, sampleRate: Int, channels: Int) {
                audioPlayer.submitPcm(samples, sampleRate, channels)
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

            override fun onCursorTextHint(isTextInput: Boolean) {
                runOnUi { hostCursorIsTextInput = isTextInput }
            }

            override fun onRttMs(rttMs: Int) {
                runOnUi { liveRttMs = rttMs }
            }

            override fun onVideoStreamReset() {
                videoDecoder.resetStream()
            }

            override fun decoderRenderedFrames(): Long = videoDecoder.snapshotStats().renderedFrames

            override fun decoderTelemetry(): Long {
                val stats = videoDecoder.snapshotStats()
                val decodeUs = (stats.decodeMs.coerceIn(0.0, 1000.0) * 1000.0).toLong()
                return (decodeUs shl 32) or stats.queuedInputFrames.toLong()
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
                runOnUi { deliverRumble(lowFreq, highFreq) }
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

    CompositionLocalProvider(LocalVoyagerFocusColor provides accent) {
    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(bg)
            .then(if (view == ConsoleView.IN_GAME) Modifier else Modifier.windowInsetsPadding(WindowInsets.displayCutout)),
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
                            SeasonalBackdrop(bg, Modifier.matchParentSize())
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
                                            modifier = Modifier.fillMaxSize().graphicsLayer { alpha = 0.56f },
                                        )
                                        Box(
                                            modifier = Modifier
                                                .fillMaxSize()
                                                .background(
                                                    Brush.verticalGradient(
                                                        listOf(
                                                            Color.Transparent,
                                                            bg.copy(alpha = 0.24f),
                                                            bg.copy(alpha = 0.48f),
                                                        ),
                                                    ),
                                                ),
                                        )
                                    }
                                }
                            }

                            Column(
                                modifier = Modifier.fillMaxSize().graphicsLayer {
                                    alpha = dashboardReveal
                                    translationY = (1f - dashboardReveal) * 8.dp.toPx()
                                },
                            ) {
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
                                                .border(1.5.dp, Color.White.copy(alpha = 0.45f), CircleShape)
                                                .voyagerFocus().clickable {
                                                    draftProfileName = profileName
                                                    showProfileDialog = true
                                                },
                                            contentAlignment = Alignment.Center,
                                        ) {
                                            ProfileAvatar(profileAvatarBitmap, badgeColor)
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

                                AnimatedContent(
                                    targetState = activeTab,
                                    modifier = Modifier.weight(1f).fillMaxWidth(),
                                    transitionSpec = {
                                        val direction = if (targetState.ordinal >= initialState.ordinal) 1 else -1
                                        (fadeIn(tween(190)) + slideInHorizontally(tween(220, easing = FastOutSlowInEasing)) { direction * it / 24 }) togetherWith
                                            (fadeOut(tween(125)) + slideOutHorizontally(tween(160)) { -direction * it / 32 })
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
                                                                    .voyagerFocus().clickable { activeTab = MainTab.LIBRARY }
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
                                                                .voyagerFocus().clickable { activeTab = MainTab.DESKTOP }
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
                                                                .voyagerFocus().clickable { activeTab = MainTab.SETTINGS }
                                                                .padding(14.dp),
                                                            horizontalArrangement = Arrangement.SpaceBetween,
                                                            verticalAlignment = Alignment.CenterVertically,
                                                        ) {
                                                            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                                                Text(s.streamQuality, color = Color.White, fontSize = 14.sp, fontWeight = FontWeight.Bold)
                                                                Text(
                                                                    text = "${mlSettings.framePacing.name} · ${effectiveFpsCap}fps",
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
                                                                    .voyagerFocus().clickable { libraryTab = key }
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
                                                                        .voyagerFocus().clickable { sourceFilter = src }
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
                                                            text = "${s.myGames} · ${filteredGames.size}",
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
                                                            isTouchMouseMode = true
                                                            keyboardPopupOpen = false
                                                            hostCursorIsTextInput = false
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
                                                    categoryIndex = settingsCategory,
                                                    onCategoryChange = { settingsCategory = it },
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
                                                    Text(s.pairedPcTitle, color = Color.White, fontSize = 16.sp, fontWeight = FontWeight.Bold)
                                                    Text(
                                                        text = if (ticketInput.isNotBlank()) hostStatus else s.notPaired,
                                                        color = muted,
                                                        fontSize = 12.sp,
                                                    )
                                                    Button(
                                                        onClick = { view = ConsoleView.QR_SCANNER },
                                                        modifier = Modifier.fillMaxWidth().height(46.dp),
                                                        colors = ButtonDefaults.buttonColors(containerColor = playGreen, contentColor = Color.White),
                                                        shape = RoundedCornerShape(8.dp),
                                                    ) {
                                                        Text(s.scanQrCode, fontWeight = FontWeight.Bold)
                                                    }
                                                    OutlinedButton(
                                                        onClick = { showPairDialog = true },
                                                        modifier = Modifier.fillMaxWidth().height(46.dp),
                                                        shape = RoundedCornerShape(8.dp),
                                                    ) {
                                                        Text(s.pcConnectionOptions, color = Color.White)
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
                                            .border(1.5.dp, Color.White.copy(alpha = 0.45f), CircleShape)
                                            .voyagerFocus().clickable {
                                                draftProfileName = profileName
                                                showProfileDialog = true
                                            },
                                        contentAlignment = Alignment.Center,
                                    ) {
                                        ProfileAvatar(profileAvatarBitmap, badgeColor)
                                    }
                                    Column(
                                        modifier = Modifier
                                            .weight(1f)
                                            .voyagerFocus().clickable { showPairDialog = true },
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
                                            .voyagerFocus().clickable { activeTab = tab }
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
                                                .voyagerFocus().clickable {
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
                                        .voyagerFocus().clickable { view = ConsoleView.MAIN }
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
                                        .voyagerFocus().clickable {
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
                val game = activeGame
                GameLaunchScreen(
                    title = game?.title ?: "Voyager GC",
                    status = splashStatus,
                    game = game,
                    art = game?.let { localArt[it.id] },
                    bg = bg,
                    accent = accent,
                    accentInk = accentInk,
                    muted = muted,
                    strings = s,
                    onContinue = {
                        view = ConsoleView.IN_GAME
                        if (nativeLoaded && sessionHandle != 0L) {
                            startStreamNow(sessionHandle)
                        }
                    },
                    onCancel = { closeGame() },
                )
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

                    if (!pauseOpen) VirtualGamepadOverlay(
                        modifier = Modifier.fillMaxSize(),
                        layout = controllerLayout,
                        layoutProfile = layoutProfile,
                        onNextProfile = { switchLayoutProfile() },
                        onLayoutChanged = { updateControllerLayout(it) },
                        editMode = editingControllerLayout,
                        onExitEditMode = { editingControllerLayout = false },
                        showOnScreenControls = !isTouchMouseMode && mlSettings.showOnScreenControls,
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
                        touchscreenAsTrackpad = isTouchMouseMode && mlSettings.touchscreenAsTrackpad,
                        remoteDesktopMouseMode = isTouchMouseMode && !mlSettings.touchscreenAsTrackpad,
                        videoAspect = videoAspect,
                        stretchToFullscreen = mlSettings.stretchToFullscreen,
                        onGamepadState = onSendOverlayGamepad,
                        onMouseInput = { dx, dy, ax, ay, isAbs, btns, wy ->
                            if (isTouchMouseMode) onSendMouse(dx, dy, ax, ay, isAbs, btns, wy, 0)
                        },
                        onDirectTapComplete = {
                            if (isTouchMouseMode && !keyboardPopupOpen) {
                                uiScope.launch {
                                    if (hostCursorIsTextInput) {
                                        keyboardPopupOpen = true
                                    } else {
                                        delay(220L)
                                        if (isTouchMouseMode && hostCursorIsTextInput && !pauseOpen) {
                                            keyboardPopupOpen = true
                                        }
                                    }
                                }
                            }
                        },
                    )

                    if (isTouchMouseMode && !pauseOpen && !editingControllerLayout && !keyboardPopupOpen) {
                        FloatingKeyboardTrigger(
                            accent = accent,
                            modifier = Modifier
                                .align(Alignment.CenterEnd)
                                .windowInsetsPadding(WindowInsets.displayCutout)
                                .padding(end = 12.dp),
                            onClick = { keyboardPopupOpen = true },
                        )
                    }

                    if (keyboardPopupOpen && !pauseOpen) {
                        RemoteKeyboardOverlay(
                            placeholder = s.keyboardHintPlaceholder,
                            accent = accent,
                            accentInk = accentInk,
                            onSendKeyboard = onSendKeyboard,
                            onDismiss = { keyboardPopupOpen = false },
                        )
                    }

                    val pacerLabel = when (mlSettings.framePacing) {
                        FramePacingMode.MIN_LATENCY -> "Raw"
                        FramePacingMode.BALANCED -> "Balanced"
                        FramePacingMode.PREFER_SMOOTHNESS_VSYNC -> "VSync"
                        FramePacingMode.CAP_TO_FPS -> "CapFPS"
                    }
                    if (showInGameStats && !editingControllerLayout && !pauseOpen) {
                        StreamStatsHud(
                            telemetry = LiveStreamTelemetry(
                                width = if (liveStreamW > 0) liveStreamW else negotiatedW,
                                height = if (liveStreamH > 0) liveStreamH else negotiatedH,
                                codecLabel = liveCodecLabel,
                                acceptedFps = if (liveAcceptedFps > 0.0) liveAcceptedFps else liveFps.toDouble(),
                                renderedFps = liveRenderedFps,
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
                            strings = s,
                            accent = accent,
                            modifier = Modifier.align(Alignment.TopStart).windowInsetsPadding(WindowInsets.displayCutout).padding(12.dp),
                        )
                    }
                    if (pauseOpen) {
                        InGameSettingsScreen(
                            strings = s,
                            settings = mlSettings,
                            statsOn = showInGameStats,
                            isTouchMouseMode = isTouchMouseMode,
                            background = bg,
                            accent = accent,
                            accentInk = accentInk,
                            onSelectTouchMouseMode = { touchMode ->
                                isTouchMouseMode = touchMode
                                if (!touchMode) keyboardPopupOpen = false
                                onSendOverlayGamepad(MobileGamepadState())
                            },
                            onOpenKeyboard = {
                                pauseOpen = false
                                keyboardPopupOpen = true
                            },
                            onSettingsChange = { updateSettings(it) },
                            onToggleStats = { showInGameStats = it },
                            onResume = { pauseOpen = false },
                            onEdit = {
                                pauseOpen = false
                                isTouchMouseMode = false
                                editingControllerLayout = true
                            },
                            onExit = { closeGame() },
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
                        layoutProfile = layoutProfile,
                        onNextProfile = { switchLayoutProfile() },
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
                title = { GamepadDialogInput(); Text(s.pairWithPc) },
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
                                    pairingGeneration++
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
                title = { GamepadDialogInput(); Text(s.addCustomGame) },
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
            val paletteChoices = listOf(DEFAULT_AVATAR_COLOR, "#2563EB", "#0E7C5A", "#7C3AED", "#0891B2", "#DC2626", "#D97706")
            AlertDialog(
                onDismissRequest = { showProfileDialog = false },
                title = { GamepadDialogInput(); Text(s.customProfile) },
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
                                .border(2.dp, Color.White.copy(alpha = 0.7f), CircleShape)
                                .voyagerFocus().clickable { avatarPicker.launch("image/*") },
                            contentAlignment = Alignment.Center,
                        ) {
                                ProfileAvatar(profileAvatarBitmap, badgeColor)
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
                        Row(
                            modifier = Modifier.horizontalScroll(rememberScrollState()),
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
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
                                        .voyagerFocus().clickable { profileColorHex = hex },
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
}

@Composable
private fun GameLaunchScreen(
    title: String,
    status: String,
    game: LibraryGameCard?,
    art: android.graphics.Bitmap?,
    bg: Color,
    accent: Color,
    accentInk: Color,
    muted: Color,
    strings: VoyagerStrings,
    onContinue: () -> Unit,
    onCancel: () -> Unit,
) {
    Box(Modifier.fillMaxSize().background(bg)) {
        SeasonalBackdrop(bg, Modifier.matchParentSize())
        if (game != null) {
            GameArtwork(
                title = game.title,
                appId = game.appId,
                local = art,
                isHero = true,
                fallbackUrl = game.fallbackImageUrl,
                modifier = Modifier.matchParentSize(),
            )
            Box(
                Modifier.matchParentSize().background(
                    Brush.linearGradient(
                        listOf(bg.copy(alpha = 0.96f), bg.copy(alpha = 0.78f), bg.copy(alpha = 0.89f)),
                    ),
                ),
            )
        }

        BoxWithConstraints(
            modifier = Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.safeDrawing).padding(horizontal = 24.dp),
            contentAlignment = Alignment.Center,
        ) {
            val wide = maxWidth >= 620.dp
            val panel = RoundedCornerShape(24.dp)
            var visible by remember { mutableStateOf(false) }
            val reveal by animateFloatAsState(
                targetValue = if (visible) 1f else 0f,
                animationSpec = tween(240, easing = FastOutSlowInEasing),
                label = "launchPanel",
            )
            LaunchedEffect(Unit) { visible = true }

            Column(
                modifier = Modifier
                    .widthIn(max = if (wide) 560.dp else 420.dp)
                    .fillMaxWidth()
                    .graphicsLayer {
                        alpha = reveal
                        translationY = (1f - reveal) * 12.dp.toPx()
                    }
                    .clip(panel)
                    .background(lerp(bg, accent, 0.08f).copy(alpha = 0.94f))
                    .border(1.dp, accent.copy(alpha = 0.28f), panel)
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 24.dp, vertical = if (wide) 20.dp else 26.dp),
                verticalArrangement = Arrangement.spacedBy(14.dp),
            ) {
                Row(horizontalArrangement = Arrangement.spacedBy(16.dp), verticalAlignment = Alignment.CenterVertically) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(33.dp),
                        color = accent,
                        strokeWidth = 2.5.dp,
                    )
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                        Text(title, color = Color.White, fontSize = 25.sp, fontWeight = FontWeight.Bold,
                            maxLines = 2, overflow = TextOverflow.Ellipsis)
                        AnimatedContent(
                            targetState = status,
                            transitionSpec = {
                                (fadeIn(tween(160)) + slideInVertically(tween(180)) { it / 3 }) togetherWith fadeOut(tween(100))
                            },
                            label = "launchStatus",
                        ) { text ->
                            Text(text, color = muted, fontSize = 13.sp, minLines = 2, maxLines = 2, overflow = TextOverflow.Ellipsis)
                        }
                    }
                }
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End)) {
                    TextButton(onClick = onCancel, modifier = Modifier.voyagerFocus(accent)) {
                        Text(strings.cancel, color = muted)
                    }
                    Button(
                        onClick = onContinue,
                        modifier = Modifier.voyagerFocus(accent),
                        colors = ButtonDefaults.buttonColors(containerColor = accent, contentColor = accentInk),
                    ) {
                        Text(strings.openStreamNow, fontWeight = FontWeight.SemiBold)
                    }
                }
            }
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
    val interaction = remember { MutableInteractionSource() }
    val isPressed by interaction.collectIsPressedAsState()
    val cardScale by animateFloatAsState(
        targetValue = if (isPressed) 0.97f else 1f,
        animationSpec = tween(if (isPressed) 95 else 185, easing = FastOutSlowInEasing),
        label = "gameTilePress",
    )
    val tileShape = RoundedCornerShape(14.dp)
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .aspectRatio(1f)
            .graphicsLayer {
                scaleX = cardScale
                scaleY = cardScale
            }
            .clip(tileShape)
            .background(Brush.linearGradient(listOf(lerp(surface, accent, 0.15f), surface)))
            .border(1.dp, if (isPressed) accent.copy(alpha = 0.72f) else border, tileShape)
            .voyagerFocus(accent)
            .clickable(interactionSource = interaction, indication = null, onClick = onClick),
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
            Text(
                text = game.tag,
                color = Color(0xFFC1D0E5),
                fontSize = 10.sp,
                fontWeight = FontWeight.Medium,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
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
    if (found.isNotEmpty()) steamLookupCache[clean.lowercase()] = found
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
        if (local != null) {
            value = local
            return@produceState
        }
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
    val displayBmp = local ?: bitmap
    displayBmp?.let {
        androidx.compose.foundation.Image(
            bitmap = it.asImageBitmap(),
            contentDescription = null,
            modifier = modifier,
            contentScale = androidx.compose.ui.layout.ContentScale.Crop,
        )
    }
}

private const val DEFAULT_AVATAR_COLOR = "#CCCCCC"

@Composable
private fun ProfileAvatar(bitmap: android.graphics.Bitmap?, background: Color) {
    if (bitmap != null) {
        androidx.compose.foundation.Image(
            bitmap = bitmap.asImageBitmap(),
            contentDescription = "Profile photo",
            modifier = Modifier.fillMaxSize(),
            contentScale = androidx.compose.ui.layout.ContentScale.Crop,
        )
    } else {
        androidx.compose.foundation.Canvas(Modifier.fillMaxSize().background(background)) {
            val edge = size.minDimension
            drawCircle(
                color = Color.White,
                radius = 0.185f * edge,
                center = androidx.compose.ui.geometry.Offset(center.x, 0.46f * edge),
            )
            drawOval(
                color = Color.White,
                topLeft = androidx.compose.ui.geometry.Offset(center.x - 0.34f * edge, 0.69f * edge),
                size = androidx.compose.ui.geometry.Size(0.68f * edge, 0.67f * edge),
            )
        }
    }
}

@Composable
private fun FloatingKeyboardTrigger(
    accent: Color,
    modifier: Modifier = Modifier,
    onClick: () -> Unit,
) {
    Box(
        modifier = modifier
            .size(44.dp)
            .clip(CircleShape)
            .background(Color(0x9910141E))
            .border(1.dp, accent.copy(alpha = 0.55f), CircleShape)
            .clickable(onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Canvas(modifier = Modifier.size(22.dp)) {
            val stroke = Stroke(width = 1.8.dp.toPx())
            drawRoundRect(
                color = Color.White.copy(alpha = 0.92f),
                topLeft = Offset(1f, size.height * 0.2f),
                size = Size(size.width - 2f, size.height * 0.62f),
                cornerRadius = androidx.compose.ui.geometry.CornerRadius(4f, 4f),
                style = stroke,
            )
            // Compact key dots + spacebar
            val dotY1 = size.height * 0.38f
            val dotY2 = size.height * 0.54f
            for (i in 0..3) {
                val x = size.width * (0.22f + i * 0.185f)
                drawCircle(Color.White.copy(alpha = 0.9f), radius = 1.5f, center = Offset(x, dotY1))
            }
            drawLine(
                color = Color.White.copy(alpha = 0.9f),
                start = Offset(size.width * 0.28f, dotY2 + 2.5f),
                end = Offset(size.width * 0.72f, dotY2 + 2.5f),
                strokeWidth = 2f,
            )
        }
    }
}

@Composable
private fun RemoteKeyboardOverlay(
    placeholder: String,
    accent: Color,
    accentInk: Color,
    onSendKeyboard: (text: String, vkCode: Int, modifiers: Int) -> Unit,
    onDismiss: () -> Unit,
) {
    val sentinel = "\u200B"
    var field by remember { mutableStateOf(TextFieldValue(sentinel, TextRange(1))) }
    val focusRequester = remember { FocusRequester() }
    val keyboardController = LocalSoftwareKeyboardController.current

    LaunchedEffect(Unit) {
        delay(60L)
        runCatching { focusRequester.requestFocus() }
        keyboardController?.show()
    }

    Box(
        modifier = Modifier
            .fillMaxSize()
            .imePadding(),
        contentAlignment = Alignment.BottomCenter,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .background(Color(0xEB0E121B))
                .border(1.dp, Color.White.copy(alpha = 0.14f))
                .padding(horizontal = 12.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .height(40.dp)
                        .clip(RoundedCornerShape(8.dp))
                        .background(Color(0xFF1A202D))
                        .border(1.dp, accent.copy(alpha = 0.65f), RoundedCornerShape(8.dp))
                        .padding(horizontal = 12.dp),
                    contentAlignment = Alignment.CenterStart,
                ) {
                    if (field.text == sentinel) {
                        Text(placeholder, color = Color(0xFF94A3B8), fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                    BasicTextField(
                        value = field,
                        onValueChange = { next ->
                            val raw = next.text
                            if (raw.isEmpty()) {
                                // User pressed Backspace on the sentinel character.
                                onSendKeyboard("", VoyagerBridge.VK_BACK, 0)
                            } else {
                                val typed = raw.replace(sentinel, "")
                                if (typed.isNotEmpty()) {
                                    onSendKeyboard(typed, 0, 0)
                                }
                            }
                            field = TextFieldValue(sentinel, TextRange(1))
                        },
                        singleLine = true,
                        textStyle = TextStyle(color = Color.White, fontSize = 14.sp),
                        cursorBrush = SolidColor(accent),
                        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Send),
                        keyboardActions = KeyboardActions(
                            onSend = { onSendKeyboard("", VoyagerBridge.VK_RETURN, 0) },
                        ),
                        modifier = Modifier
                            .fillMaxWidth()
                            .focusRequester(focusRequester),
                    )
                }
                Button(
                    onClick = {
                        keyboardController?.hide()
                        onDismiss()
                    },
                    modifier = Modifier.height(40.dp),
                    colors = ButtonDefaults.buttonColors(containerColor = accent, contentColor = accentInk),
                    shape = RoundedCornerShape(8.dp),
                    contentPadding = PaddingValues(horizontal = 14.dp, vertical = 0.dp),
                ) {
                    Text("Done", fontWeight = FontWeight.Bold, fontSize = 13.sp)
                }
            }

            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                val quickKeys = listOf(
                    Triple("Esc", VoyagerBridge.VK_ESCAPE, 0),
                    Triple("Tab", VoyagerBridge.VK_TAB, 0),
                    Triple("Enter", VoyagerBridge.VK_RETURN, 0),
                    Triple("⌫", VoyagerBridge.VK_BACK, 0),
                    Triple("Del", VoyagerBridge.VK_DELETE, 0),
                    Triple("←", VoyagerBridge.VK_LEFT, 0),
                    Triple("↑", VoyagerBridge.VK_UP, 0),
                    Triple("↓", VoyagerBridge.VK_DOWN, 0),
                    Triple("→", VoyagerBridge.VK_RIGHT, 0),
                    Triple("Ctrl+A", 0x41, 1),
                    Triple("Ctrl+C", 0x43, 1),
                    Triple("Ctrl+V", 0x56, 1),
                )
                for ((label, vk, mod) in quickKeys) {
                    Box(
                        modifier = Modifier
                            .height(34.dp)
                            .clip(RoundedCornerShape(7.dp))
                            .background(Color(0xFF1F2636))
                            .border(1.dp, Color.White.copy(alpha = 0.14f), RoundedCornerShape(7.dp))
                            .clickable { onSendKeyboard("", vk, mod) }
                            .padding(horizontal = 11.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(label, color = Color.White, fontSize = 12.sp, fontWeight = FontWeight.SemiBold)
                    }
                }
            }
        }
    }
}
