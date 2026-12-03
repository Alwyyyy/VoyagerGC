package dev.alwyyyy.voyagergc

import android.icu.util.IslamicCalendar
import androidx.annotation.DrawableRes
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.res.painterResource
import java.time.LocalDate
import kotlinx.coroutines.delay

private enum class SeasonalScene(@DrawableRes val image: Int, val tint: Color) {
    ORBIT(R.drawable.voyager_orbit, Color(0xFF0D1421)),
    WINTER(R.drawable.voyager_winter, Color(0xFF112538)),
    CHRISTMAS(R.drawable.voyager_christmas, Color(0xFF14251D)),
    HALLOWEEN(R.drawable.voyager_halloween, Color(0xFF251923)),
    RAMADAN(R.drawable.voyager_ramadan, Color(0xFF192A25)),
    VALENTINE(R.drawable.voyager_valentine, Color(0xFF301B2A));

    companion object {
        fun now(): SeasonalScene {
            val date = LocalDate.now()
            val day = date.dayOfMonth
            val month = date.monthValue
            val islamic = IslamicCalendar().apply {
                setCalculationType(IslamicCalendar.CalculationType.ISLAMIC_UMALQURA)
                timeInMillis = System.currentTimeMillis()
            }
            return when {
                islamic.get(IslamicCalendar.MONTH) == IslamicCalendar.RAMADAN -> RAMADAN
                month == 12 && day in 18..26 -> CHRISTMAS
                month == 10 && day in 24..31 -> HALLOWEEN
                month == 2 && day in 10..14 -> VALENTINE
                month == 12 || month <= 2 -> WINTER
                else -> ORBIT
            }
        }
    }
}

@Composable
internal fun SeasonalBackdrop(background: Color, modifier: Modifier = Modifier) {
    val scene by produceState(SeasonalScene.now()) {
        while (true) {
            value = SeasonalScene.now()
            delay(60_000)
        }
    }
    Box(modifier) {
        Image(
            painter = painterResource(scene.image),
            contentDescription = null,
            contentScale = ContentScale.Crop,
            alignment = Alignment.TopCenter,
            modifier = Modifier.matchParentSize(),
        )
        Box(
            Modifier.matchParentSize().background(
                Brush.verticalGradient(
                    0f to scene.tint.copy(alpha = 0.42f),
                    0.35f to scene.tint.copy(alpha = 0.63f),
                    0.72f to background.copy(alpha = 0.94f),
                    1f to background,
                ),
            ),
        )
    }
}
