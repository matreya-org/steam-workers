package org.steamworkers.diag

import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.Drawable
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.graphics.drawable.StateListDrawable
import android.widget.Button
import android.widget.LinearLayout
import android.widget.TextView

/** Цвета приложения (те же, что на сайте проекта). */
object Palette {
    val bg = Color.parseColor("#1B1B1B")
    val card = Color.parseColor("#262626")
    val accent = Color.parseColor("#005C80") // только заливка: на тёмном фоне как цвет текста не читается
    val light = Color.parseColor("#6EC3EA")
    val muted = Color.parseColor("#BDBDBD")
    val quiet = Color.parseColor("#B0B0B0")
    val ok = Color.parseColor("#8CDCA0")
    val error = Color.parseColor("#FF9678")
    val disabled = Color.parseColor("#808080")
    val line = Color.parseColor("#4A4A4A")
}

fun Context.dp(v: Int) = (v * resources.displayMetrics.density).toInt()

fun Context.label(s: String, size: Float, color: Int = Color.WHITE, bold: Boolean = false) = TextView(this).apply {
    text = s
    textSize = size
    setTextColor(color)
    if (bold) typeface = Typeface.DEFAULT_BOLD
}

/** FILLED — одна главная на экране, OUTLINED — второстепенная, TEXT — редкая. */
enum class ButtonKind { FILLED, OUTLINED, TEXT }

fun Context.styledButton(label: String, kind: ButtonKind, onClick: () -> Unit) = Button(this).apply {
    text = label
    isAllCaps = false
    textSize = 16f
    stateListAnimator = null
    minHeight = dp(48)
    minimumHeight = dp(48)
    minWidth = dp(48)
    minimumWidth = dp(48)

    fun shape(fill: Int, stroke: Int?): Drawable = GradientDrawable().apply {
        cornerRadius = dp(8).toFloat()
        setColor(fill)
        if (stroke != null) setStroke(dp(1), stroke)
    }
    val enabledShape = when (kind) {
        ButtonKind.FILLED -> shape(Palette.accent, null)
        ButtonKind.OUTLINED -> shape(Color.TRANSPARENT, Palette.light)
        ButtonKind.TEXT -> shape(Color.TRANSPARENT, null)
    }
    val disabledShape = when (kind) {
        ButtonKind.FILLED -> shape(Palette.card, null)
        ButtonKind.OUTLINED -> shape(Color.TRANSPARENT, Palette.line)
        ButtonKind.TEXT -> shape(Color.TRANSPARENT, null)
    }
    val states = StateListDrawable().apply {
        addState(intArrayOf(-android.R.attr.state_enabled), disabledShape)
        addState(intArrayOf(), enabledShape)
    }
    background = RippleDrawable(ColorStateList.valueOf(0x40FFFFFF), states, shape(Color.WHITE, null))
    val textColor = if (kind == ButtonKind.FILLED) Color.WHITE else Palette.light
    setTextColor(ColorStateList(arrayOf(intArrayOf(-android.R.attr.state_enabled), intArrayOf()), intArrayOf(Palette.disabled, textColor)))
    setPadding(dp(14), dp(8), dp(14), dp(8))
    setOnClickListener { onClick() }
}

/** Строка во всю ширину с отступом сверху (в dp). */
fun Context.row(top: Int = 0, height: Int = LinearLayout.LayoutParams.WRAP_CONTENT) =
    LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, if (height > 0) dp(height) else height).apply { topMargin = dp(top) }

fun Context.column(padding: Int = 0, fill: Int? = null) = LinearLayout(this).apply {
    orientation = LinearLayout.VERTICAL
    if (padding > 0) setPadding(dp(padding), dp(padding), dp(padding), dp(padding))
    if (fill != null) background = GradientDrawable().apply { cornerRadius = dp(10).toFloat(); setColor(fill) }
}
