package dev.alwyyyy.voyagergc

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandHorizontally
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkHorizontally
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.composed
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.foundation.clickable
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInParent
import androidx.compose.ui.res.painterResource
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
            Icon(
                painter = painterResource(R.drawable.ic_voyager_pc),
                contentDescription = null,
                modifier = Modifier.size(22.dp),
                tint = if (isOnline) accent else Color(0xFFA3A8B5),
            )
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
                .background(
                    Brush.verticalGradient(
                        listOf(lerp(Color(0xFA152133), playGreen, 0.17f), Color(0xFA0B1321)),
                    ),
                )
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
                        isSelected -> lerp(Color(0xFF202D43), playGreen, 0.40f)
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
                val iconScale by animateFloatAsState(
                    targetValue = if (isPreviewing) 0.92f else 1f,
                    animationSpec = spring(dampingRatio = Spring.DampingRatioNoBouncy, stiffness = Spring.StiffnessMedium),
                    label = "tabIconPress",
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
                        .voyagerFocus(accent)
                        .semantics { selected = activeIndex == idx }
                        .clickable(role = Role.Tab) { onSelectIndex(idx) }
                        .padding(horizontal = if (isSelected) 16.dp else 14.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Box(Modifier.graphicsLayer { scaleX = iconScale
                        scaleY = iconScale }) {
                        NavVectorIcon(
                            kind = iconKind,
                            color = contentTint,
                        )
                    }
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
private fun NavVectorIcon(kind: Int, color: Color) {
    val icon = when (kind) {
        0 -> R.drawable.ic_voyager_home
        1 -> R.drawable.ic_voyager_library
        2 -> R.drawable.ic_voyager_pc
        else -> R.drawable.ic_voyager_settings
    }
    Icon(
        painter = painterResource(icon),
        contentDescription = null,
        modifier = Modifier.size(22.dp),
        tint = color,
    )
}

// Draw the focus ring inside the bounds so it stays visible in clipped cards.
internal val LocalVoyagerFocusColor = androidx.compose.runtime.staticCompositionLocalOf { Color(0xFF77B9FF) }

internal fun Modifier.voyagerFocus(tint: Color? = null): Modifier = composed {
    val focusTint = tint ?: LocalVoyagerFocusColor.current
    var focused by remember { mutableStateOf(false) }
    this.onFocusChanged { focused = it.isFocused }
        .border(if (focused) 2.dp else 0.dp, if (focused) focusTint else Color.Transparent, RoundedCornerShape(8.dp))
}


// Compose dialogs have their own Window, so Activity key dispatch does not see these buttons.
@Composable
internal fun GamepadDialogInput() {
    val view = androidx.compose.ui.platform.LocalView.current
    androidx.compose.runtime.DisposableEffect(view) {
        val provider = generateSequence(view.parent) { it.parent }
            .filterIsInstance<androidx.compose.ui.window.DialogWindowProvider>().firstOrNull()
        val window = provider?.window
        val original = window?.callback
        if (window == null || original == null) return@DisposableEffect onDispose {}
        val callback = object : android.view.Window.Callback by original {
            override fun dispatchKeyEvent(event: android.view.KeyEvent): Boolean {
                val key = when (event.keyCode) {
                    android.view.KeyEvent.KEYCODE_BUTTON_A -> android.view.KeyEvent.KEYCODE_DPAD_CENTER
                    android.view.KeyEvent.KEYCODE_BUTTON_B -> android.view.KeyEvent.KEYCODE_BACK
                    else -> return original.dispatchKeyEvent(event)
                }
                return original.dispatchKeyEvent(android.view.KeyEvent(
                    event.downTime, event.eventTime, event.action, key, event.repeatCount,
                ))
            }
        }
        window.callback = callback
        onDispose { if (window.callback === callback) window.callback = original }
    }
}
