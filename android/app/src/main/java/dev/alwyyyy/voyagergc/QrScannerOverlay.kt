package dev.alwyyyy.voyagergc

import android.Manifest
import android.content.pm.PackageManager
import android.util.Size
import android.view.MotionEvent
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.camera.core.CameraSelector
import androidx.camera.core.FocusMeteringAction
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.ImageProxy
import androidx.camera.core.Preview
import androidx.camera.core.resolutionselector.ResolutionSelector
import androidx.camera.core.resolutionselector.ResolutionStrategy
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.view.PreviewView
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.content.ContextCompat
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.common.GlobalHistogramBinarizer
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

@Composable
fun QrScannerOverlay(
    onQrScanned: (String) -> Unit,
    onClose: () -> Unit,
) {
    val context = LocalContext.current
    val activity = context as? ComponentActivity
    val accent = Color(0xFFF59E0B)
    val bg = Color(0xFF0D1014)

    var hasPermission by remember {
        mutableStateOf(
            ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) ==
                PackageManager.PERMISSION_GRANTED,
        )
    }
    var statusMessage by remember {
        mutableStateOf("Point at the QR code on http://127.0.0.1:48900 (tap screen to focus)")
    }

    val permissionLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.RequestPermission(),
    ) { granted ->
        hasPermission = granted
        if (!granted) {
            statusMessage = "Camera permission is required to scan the PC pairing QR code."
        }
    }

    LaunchedEffect(Unit) {
        if (!hasPermission) {
            permissionLauncher.launch(Manifest.permission.CAMERA)
        }
    }

    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(bg),
    ) {
        if (hasPermission && activity != null) {
            val handled = remember { AtomicBoolean(false) }
            val executor = remember { Executors.newSingleThreadExecutor() }
            val reader = remember { QRCodeReader() }
            val hints = remember {
                mapOf(
                    DecodeHintType.TRY_HARDER to true,
                    DecodeHintType.CHARACTER_SET to "UTF-8",
                )
            }

            DisposableEffect(Unit) {
                onDispose {
                    try {
                        ProcessCameraProvider.getInstance(context).get().unbindAll()
                    } catch (_: Throwable) {
                    }
                    executor.shutdown()
                }
            }

            AndroidView(
                modifier = Modifier.fillMaxSize(),
                factory = { ctx ->
                    val previewView = PreviewView(ctx).apply {
                        scaleType = PreviewView.ScaleType.FILL_CENTER
                    }
                    val cameraProviderFuture = ProcessCameraProvider.getInstance(ctx)
                    cameraProviderFuture.addListener(
                        {
                            try {
                                val provider = cameraProviderFuture.get()
                                val preview = Preview.Builder().build().also {
                                    it.surfaceProvider = previewView.surfaceProvider
                                }
                                val resSelector = ResolutionSelector.Builder()
                                    .setResolutionStrategy(
                                        ResolutionStrategy(
                                            Size(1280, 720),
                                            ResolutionStrategy.FALLBACK_RULE_CLOSEST_HIGHER_THEN_LOWER,
                                        ),
                                    )
                                    .build()
                                val analysis = ImageAnalysis.Builder()
                                    .setResolutionSelector(resSelector)
                                    .setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST)
                                    .build()
                                    .also { imageAnalysis ->
                                        imageAnalysis.setAnalyzer(executor) { proxy ->
                                            decodeQrFromImageProxy(
                                                proxy = proxy,
                                                reader = reader,
                                                hints = hints,
                                                onText = { text ->
                                                    if (text.startsWith("voyager://v1/")) {
                                                        if (handled.compareAndSet(false, true)) {
                                                            ContextCompat.getMainExecutor(ctx).execute {
                                                                onQrScanned(text)
                                                            }
                                                        }
                                                    } else {
                                                        ContextCompat.getMainExecutor(ctx).execute {
                                                            statusMessage = "QR detected, but not a Voyager GC code."
                                                        }
                                                    }
                                                },
                                            )
                                        }
                                    }

                                provider.unbindAll()
                                val camera = provider.bindToLifecycle(
                                    activity,
                                    CameraSelector.DEFAULT_BACK_CAMERA,
                                    preview,
                                    analysis,
                                )

                                // Tap-to-focus on PreviewView for bright PC monitors
                                previewView.setOnTouchListener { view, ev ->
                                    if (ev.action == MotionEvent.ACTION_UP) {
                                        val point = previewView.meteringPointFactory.createPoint(ev.x, ev.y)
                                        val action = FocusMeteringAction.Builder(point).build()
                                        camera.cameraControl.startFocusAndMetering(action)
                                        view.performClick()
                                    }
                                    true
                                }
                            } catch (e: Throwable) {
                                statusMessage = "Camera error: ${e.message ?: "unavailable"}"
                            }
                        },
                        ContextCompat.getMainExecutor(ctx),
                    )
                    previewView
                },
            )

            Box(
                modifier = Modifier
                    .align(Alignment.Center)
                    .size(250.dp)
                    .border(2.dp, accent, RoundedCornerShape(14.dp)),
            )
        } else {
            Column(
                modifier = Modifier
                    .align(Alignment.Center)
                    .padding(24.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Text(
                    text = "Camera Access Needed",
                    color = Color.White,
                    fontSize = 20.sp,
                    fontWeight = FontWeight.Bold,
                )
                Text(
                    text = statusMessage,
                    color = Color(0xFF98A6B8),
                    fontSize = 14.sp,
                )
                Button(
                    onClick = { permissionLauncher.launch(Manifest.permission.CAMERA) },
                    colors = ButtonDefaults.buttonColors(
                        containerColor = accent,
                        contentColor = Color(0xFF0D1014),
                    ),
                ) {
                    Text("Allow Camera")
                }
            }
        }

        Row(
            modifier = Modifier
                .fillMaxWidth()
                .align(Alignment.TopCenter)
                .background(Color(0xCC0D1014))
                .padding(horizontal = 20.dp, vertical = 14.dp),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = "Scan Voyager GC QR",
                    color = Color.White,
                    fontSize = 16.sp,
                    fontWeight = FontWeight.Bold,
                )
                Text(
                    text = statusMessage,
                    color = Color(0xFF98A6B8),
                    fontSize = 12.sp,
                )
            }
            Spacer(modifier = Modifier.width(12.dp))
            OutlinedButton(onClick = onClose) {
                Text("Cancel", color = Color.White)
            }
        }
    }
}

private fun decodeQrFromImageProxy(
    proxy: ImageProxy,
    reader: QRCodeReader,
    hints: Map<DecodeHintType, Any>,
    onText: (String) -> Unit,
) {
    try {
        val plane = proxy.planes.firstOrNull() ?: return
        val width = proxy.width
        val height = proxy.height
        val rowStride = plane.rowStride
        val buffer = plane.buffer
        val data = ByteArray(buffer.remaining())
        buffer.get(data)

        val luminance = if (rowStride == width) {
            data
        } else {
            val packed = ByteArray(width * height)
            for (row in 0 until height) {
                val srcOffset = row * rowStride
                if (srcOffset + width <= data.size) {
                    System.arraycopy(data, srcOffset, packed, row * width, width)
                }
            }
            packed
        }

        // Pass 1 & 2: Full-frame HybridBinarizer + GlobalHistogramBinarizer (great for bright PC screens)
        val source = PlanarYUVLuminanceSource(luminance, width, height, 0, 0, width, height, false)
        val decoded = tryDecode(reader, source, hints)
            ?: run {
                // Pass 3: Rotate 90 degrees clockwise for portrait/sensor orientation mismatch
                val rotated = rotateLuminance90(luminance, width, height)
                val rotSource = PlanarYUVLuminanceSource(rotated, height, width, 0, 0, height, width, false)
                tryDecode(reader, rotSource, hints)
            }

        if (!decoded.isNullOrBlank()) {
            onText(decoded.trim())
        }
    } catch (_: Throwable) {
    } finally {
        reader.reset()
        proxy.close()
    }
}

private fun tryDecode(
    reader: QRCodeReader,
    source: PlanarYUVLuminanceSource,
    hints: Map<DecodeHintType, Any>,
): String? {
    try {
        val res = reader.decode(BinaryBitmap(HybridBinarizer(source)), hints)
        if (!res.text.isNullOrBlank()) return res.text
    } catch (_: Throwable) {
    } finally {
        reader.reset()
    }
    try {
        val res = reader.decode(BinaryBitmap(GlobalHistogramBinarizer(source)), hints)
        if (!res.text.isNullOrBlank()) return res.text
    } catch (_: Throwable) {
    } finally {
        reader.reset()
    }
    return null
}

private fun rotateLuminance90(src: ByteArray, width: Int, height: Int): ByteArray {
    val dst = ByteArray(width * height)
    for (y in 0 until height) {
        val rowOffset = y * width
        for (x in 0 until width) {
            dst[x * height + (height - 1 - y)] = src[rowOffset + x]
        }
    }
    return dst
}
