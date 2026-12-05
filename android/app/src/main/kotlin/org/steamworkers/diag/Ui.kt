package org.steamworkers.diag

import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.ColorFilter
import android.graphics.Paint
import android.graphics.PixelFormat
import android.graphics.Typeface
import android.graphics.drawable.Drawable
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.graphics.drawable.StateListDrawable
import android.widget.Button
import android.widget.LinearLayout
import android.widget.TextView

/** Космические цвета: те же, что в теме OpenCode и в программе для компьютера. */
object Palette {
    val bg = Color.parseColor("#0B0E1A")
    val card = Color.parseColor("#141931")
    val accent = Color.parseColor("#5B45E0") // только заливка: на тёмном фоне как цвет текста не читается
    val light = Color.parseColor("#8FD8FF")
    val text = Color.parseColor("#F2F4FF")
    val muted = Color.parseColor("#B9BEE0")
    val quiet = Color.parseColor("#A4A9CC")
    val ok = Color.parseColor("#8CE8B0")
    val error = Color.parseColor("#FF9E8A")
    val disabled = Color.parseColor("#6E739A")
    val line = Color.parseColor("#3A4272")
}

/** Звёздное небо под экраном. Положение звезды зависит только от её клетки: при повороте небо не перемешивается. */
class Starfield(private val density: Float) : Drawable() {
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG)

    override fun draw(canvas: Canvas) {
        canvas.drawColor(Palette.bg)
        val cell = 74 * density
        var y = 0
        while (y * cell < bounds.height()) {
            var x = 0
            while (x * cell < bounds.width()) {
                val random = java.util.Random(x * 7919L + y * 104729L + 17L)
                val px = (x + random.nextFloat()) * cell
                val py = (y + random.nextFloat()) * cell
                val size = random.nextFloat()
                paint.color = if (size > 0.85f) Palette.light else Palette.text
                paint.alpha = (40 + size * 110).toInt()
                canvas.drawCircle(px, py, (0.5f + size * 0.9f) * density, paint)
                x++
            }
            y++
        }
    }

    override fun setAlpha(alpha: Int) {}
    override fun setColorFilter(colorFilter: ColorFilter?) {}

    @Deprecated("Deprecated in Java")
    override fun getOpacity() = PixelFormat.OPAQUE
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
        cornerRadius = dp(12).toFloat()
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
    if (fill != null) background = GradientDrawable().apply { cornerRadius = dp(14).toFloat(); setColor(fill); setStroke(dp(1), Palette.line) }
}
