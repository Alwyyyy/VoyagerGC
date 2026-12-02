package dev.alwyyyy.voyagergc

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandHorizontally
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkHorizontally
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInParent
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/**
 * Circular PC Host avatar with live online/offline indicator dot for top-left header.
 */
@Composable
fun PcHostAvatarButton(
    isOnline: Boolean,
    accent: Color,
    surface: Color,
    border: Color,
    bg: Color,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Box(
        modifier = modifier
            .size(42.dp)
            .clickable(onClick = onClick),
    ) {
        Box(
            modifier = Modifier
                .fillMaxSize()
                .clip(CircleShape)
                .background(surface)
                .border(1.2.dp, if (isOnline) accent.copy(alpha = 0.7f) else border, CircleShape),
            contentAlignment = Alignment.Center,
        ) {
            Canvas(modifier = Modifier.size(20.dp)) {
                val stroke = Stroke(width = 1.9.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round)
                val ink = if (isOnline) Color.White else Color(0xFFA3A8B5)
                drawRoundRect(
                    color = ink,
                    topLeft = Offset(size.width * 0.08f, size.height * 0.14f),
                    size = Size(size.width * 0.84f, size.height * 0.54f),
                    cornerRadius = CornerRadius(2.5.dp.toPx(), 2.5.dp.toPx()),
                    style = stroke,
                )
                drawLine(
                    color = ink,
                    start = Offset(size.width * 0.5f, size.height * 0.68f),
                    end = Offset(size.width * 0.5f, size.height * 0.84f),
                    strokeWidth = 1.9.dp.toPx(),
                    cap = StrokeCap.Round,
                )
                drawLine(
                    color = ink,
                    start = Offset(size.width * 0.30f, size.height * 0.86f),
                    end = Offset(size.width * 0.70f, size.height * 0.86f),
                    strokeWidth = 1.9.dp.toPx(),
                    cap = StrokeCap.Round,
                )
            }
        }
        Box(
            modifier = Modifier
                .align(Alignment.BottomEnd)
                .size(11.dp)
                .clip(CircleShape)
                .background(if (isOnline) accent else Color(0xFFEF4444))
                .border(2.dp, bg, CircleShape),
        )
    }
}

/**
 * Floating translucent pill-shaped bottom navigation bar matching Voyager GC's dark emerald theme.
 * Supports press-and-hold preview with translucent highlight: the tab switches smoothly upon release.
 */
@Composable
fun FloatingPillBottomBar(
    tabs: List<Pair<Int, String>>,
    activeIndex: Int,
    playGreen: Color,
    accent: Color,
    border: Color,
    onSelectIndex: (Int) -> Unit,
    modifier: Modifier = Modifier,
) {
    var pressedIndex by remember { mutableStateOf<Int?>(null) }
    val itemBounds = remember { mutableStateMapOf<Int, Pair<Float, Float>>() }
    val visualSelected = pressedIndex ?: activeIndex

    Box(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 20.dp, vertical = 12.dp),
        contentAlignment = Alignment.Center,
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .widthIn(max = 420.dp)
                .height(62.dp)
                .clip(RoundedCornerShape(999.dp))
                .background(Color(0xD616181D))
                .border(1.dp, border.copy(alpha = 0.85f), RoundedCornerShape(999.dp))
                .pointerInput(tabs.size) {
                    awaitEachGesture {
                        val down = awaitFirstDown(requireUnconsumed = false)
                        fun hitTest(x: Float): Int {
                            for ((idx, range) in itemBounds) {
                                if (x >= range.first && x <= range.second) return idx
                            }
                            if (tabs.isEmpty()) return 0
                            val slotW = size.width.toFloat() / tabs.size
                            return (x / slotW).toInt().coerceIn(0, tabs.lastIndex)
                        }

                        var currentIdx = hitTest(down.position.x)
                        pressedIndex = currentIdx
                        down.consume()

                        var releasedInside = true
                        do {
                            val event = awaitPointerEvent()
                            val change = event.changes.firstOrNull { it.id == down.id } ?: event.changes.firstOrNull()
                            if (change != null) {
                                if (change.pressed) {
                                    val yOk = change.position.y >= -48f && change.position.y <= size.height + 48f
                                    releasedInside = yOk
                                    if (yOk) {
                                        currentIdx = hitTest(change.position.x)
                                        pressedIndex = currentIdx
                                    } else {
                                        pressedIndex = null
                                    }
                                    change.consume()
                                }
                            }
                        } while (event.changes.any { it.pressed })

                        val commitIdx = pressedIndex
                        pressedIndex = null
                        if (releasedInside && commitIdx != null) {
                            onSelectIndex(commitIdx)
                        }
                    }
                }
                .padding(horizontal = 8.dp, vertical = 7.dp),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            tabs.forEachIndexed { idx, (iconKind, label) ->
                val isPreviewing = pressedIndex == idx
                val isSelected = visualSelected == idx
                val pillBg by animateColorAsState(
                    targetValue = when {
                        isPreviewing -> playGreen.copy(alpha = 0.42f)
                        isSelected -> Color(0xCC272B35)
                        else -> Color.Transparent
                    },
                    animationSpec = tween(160),
                    label = "pillBg",
                )
                val pillBorder by animateColorAsState(
                    targetValue = when {
                        isPreviewing -> accent.copy(alpha = 0.8f)
                        isSelected -> accent.copy(alpha = 0.35f)
                        else -> Color.Transparent
                    },
                    animationSpec = tween(160),
                    label = "pillBorder",
                )
                val contentTint by animateColorAsState(
                    targetValue = when {
                        isPreviewing -> accent
                        isSelected -> Color.White
                        else -> Color(0xFFA3A8B5)
                    },
                    animationSpec = tween(160),
                    label = "contentTint",
                )

                Row(
                    modifier = Modifier
                        .height(48.dp)
                        .clip(RoundedCornerShape(999.dp))
                        .background(pillBg)
                        .border(1.dp, pillBorder, RoundedCornerShape(999.dp))
                        .animateContentSize(
                            animationSpec = spring(
                                dampingRatio = Spring.DampingRatioNoBouncy,
                                stiffness = Spring.StiffnessMediumLow,
                            ),
                        )
                        .onGloballyPositioned { coords ->
                            val left = coords.positionInParent().x
                            itemBounds[idx] = left to (left + coords.size.width)
                        }
                        .padding(horizontal = if (isSelected) 16.dp else 14.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    NavVectorIcon(
                        kind = iconKind,
                        color = contentTint,
                        filled = isSelected,
                    )
                    AnimatedVisibility(
                        visible = isSelected,
                        enter = fadeIn(tween(140)) + expandHorizontally(tween(180)),
                        exit = fadeOut(tween(110)) + shrinkHorizontally(tween(160)),
                    ) {
                        Text(
                            text = label,
                            color = contentTint,
                            fontSize = 13.sp,
                            fontWeight = FontWeight.Bold,
                            maxLines = 1,
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun NavVectorIcon(
    kind: Int,
    color: Color,
    filled: Boolean,
) {
    Canvas(modifier = Modifier.size(20.dp)) {
        val sw = 1.9.dp.toPx()
        val stroke = Stroke(width = sw, cap = StrokeCap.Round, join = StrokeJoin.Round)
        when (kind) {
            0 -> { // Home
                val p = Path().apply {
                    moveTo(size.width * 0.14f, size.height * 0.48f)
                    lineTo(size.width * 0.50f, size.height * 0.15f)
                    lineTo(size.width * 0.86f, size.height * 0.48f)
                    lineTo(size.width * 0.86f, size.height * 0.85f)
                    lineTo(size.width * 0.62f, size.height * 0.85f)
                    lineTo(size.width * 0.62f, size.height * 0.60f)
                    lineTo(size.width * 0.38f, size.height * 0.60f)
                    lineTo(size.width * 0.38f, size.height * 0.85f)
                    lineTo(size.width * 0.14f, size.height * 0.85f)
                    close()
                }
                if (filled) drawPath(p, color = color) else drawPath(p, color = color, style = stroke)
            }
            1 -> { // Library (2x2 grid)
                val gap = size.width * 0.12f
                val cell = (size.width * 0.72f - gap) / 2f
                val start = size.width * 0.14f
                val cr = CornerRadius(2.4.dp.toPx(), 2.4.dp.toPx())
                for (r in 0..1) {
                    for (c in 0..1) {
                        val tl = Offset(start + c * (cell + gap), start + r * (cell + gap))
                        if (filled) {
                            drawRoundRect(color = color, topLeft = tl, size = Size(cell, cell), cornerRadius = cr)
                        } else {
                            drawRoundRect(color = color, topLeft = tl, size = Size(cell, cell), cornerRadius = cr, style = stroke)
                        }
                    }
                }
            }
            2 -> { // Desktop monitor
                drawRoundRect(
                    color = color,
                    topLeft = Offset(size.width * 0.10f, size.height * 0.16f),
                    size = Size(size.width * 0.80f, size.height * 0.52f),
                    cornerRadius = CornerRadius(2.5.dp.toPx(), 2.5.dp.toPx()),
                    style = stroke,
                )
                drawLine(color, Offset(size.width * 0.5f, size.height * 0.68f), Offset(size.width * 0.5f, size.height * 0.84f), sw, StrokeCap.Round)
                drawLine(color, Offset(size.width * 0.30f, size.height * 0.85f), Offset(size.width * 0.70f, size.height * 0.85f), sw, StrokeCap.Round)
            }
            else -> { // Settings (sliders)
                val ys = listOf(0.26f, 0.50f, 0.74f)
                val xs = listOf(0.36f, 0.68f, 0.44f)
                ys.forEachIndexed { i, yf ->
                    val y = size.height * yf
                    drawLine(color, Offset(size.width * 0.12f, y), Offset(size.width * 0.88f, y), sw, StrokeCap.Round)
                    drawCircle(
                        color = color,
                        radius = 2.6.dp.toPx(),
                        center = Offset(size.width * xs[i], y),
                    )
                }
            }
        }
    }
}
