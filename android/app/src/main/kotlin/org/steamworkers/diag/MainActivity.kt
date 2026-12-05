package org.steamworkers.diag

import android.Manifest
import android.app.Activity
import android.app.AlertDialog
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Color
import android.graphics.Typeface
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.view.Gravity
import android.view.WindowInsets
import android.widget.Button
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import kotlin.concurrent.thread

/** Главный экран: одна главная кнопка. Вход, запуск движка и открытие OpenCode выполняются по порядку. */
class MainActivity : Activity() {
    private val ui = Handler(Looper.getMainLooper())
    private lateinit var keyLine: TextView
    private lateinit var engineLine: TextView
    private lateinit var note: TextView
    private lateinit var primary: Button
    @Volatile private var busy = false

    private val bg = Color.parseColor("#1B1B1B")
    private val card = Color.parseColor("#262626")
    private val accent = Color.parseColor("#005C80")

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.statusBarColor = bg
        val col = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(20), dp(20), dp(20), dp(20))
        }
        col.addView(text("Steam Workers", 28f, Color.WHITE, bold = true))
        col.addView(text("OpenCode на вашем телефоне с бесплатными нейросетями. Нейросеть выбирается и меняется сама.", 15f, Color.parseColor("#B8B8B8"), top = 6))
        col.addView(text("Лучше всего подходит для сайтов и исходного кода приложений Android: сайт сразу виден в предпросмотре. Собрать приложение Android на самом телефоне нельзя.", 14f, Color.parseColor("#8FB8CC"), top = 8))

        val box = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(card)
            setPadding(dp(16), dp(14), dp(16), dp(14))
        }
        keyLine = text("", 16f, Color.WHITE)
        engineLine = text("", 16f, Color.WHITE, top = 8)
        box.addView(keyLine)
        box.addView(engineLine)
        col.addView(box, lp(top = 20))

        primary = button("Открыть OpenCode", accent) { onPrimary() }
        col.addView(primary, lp(top = 20, h = 64))
        col.addView(button("Предпросмотр сайта", card) {
            if (EngineService.running) startActivity(Intent(this, PreviewActivity::class.java))
            else setNote("Сначала откройте OpenCode: предпросмотр работает вместе с движком.")
        }, lp(top = 10))
        col.addView(button("Остановить движок", card) {
            startService(Intent(this, EngineService::class.java).setAction(EngineService.ACTION_STOP))
        }, lp(top = 10))
        col.addView(button("Войти в OpenRouter заново", card) { thread { signInFlow(force = true) } }, lp(top = 10))

        note = text("", 14f, Color.parseColor("#FFC878"), top = 16)
        col.addView(note)
        col.addView(text("Важно. Всё, что вы пишете нейросети, уходит бесплатным сервисам, и они могут это хранить. Не вводите пароли, личные данные и чужие секреты.", 13f, Color.parseColor("#9A9A9A"), top = 16))
        col.addView(button("Для опытных: диагностика", Color.TRANSPARENT) { startActivity(Intent(this, DiagActivity::class.java)) }, lp(top = 12))

        val scroll = ScrollView(this).apply { setBackgroundColor(bg); addView(col) }
        setContentView(scroll)
        scroll.setOnApplyWindowInsetsListener { v, insets ->
            val b = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout())
            v.setPadding(b.left, b.top, b.right, b.bottom)
            insets
        }

        if (!getSharedPreferences("sw", MODE_PRIVATE).getBoolean("privacy_ok", false)) {
            AlertDialog.Builder(this)
                .setTitle("Перед началом")
                .setMessage("Всё, что вы напишете нейросети, уходит бесплатным сервисам, и они могут это хранить. Не вводите пароли, личные данные и чужие секреты. Продолжить?")
                .setPositiveButton("Продолжить") { _, _ -> getSharedPreferences("sw", MODE_PRIVATE).edit().putBoolean("privacy_ok", true).apply() }
                .setNegativeButton("Выйти") { _, _ -> finish() }
                .setCancelable(false).show()
        }
        if (Build.VERSION.SDK_INT >= 33 && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 1)
        }
    }

    override fun onResume() {
        super.onResume()
        tick()
    }

    override fun onPause() {
        ui.removeCallbacksAndMessages(null)
        super.onPause()
    }

    private fun tick() {
        val has = Engine.hasKey(this)
        val last = Engine.lastSignIn(this)
        keyLine.text = if (last.startsWith("NOLIMIT")) "Ключ OpenRouter: без лимита расходов, не используется. Войдите заново"
        else if (!has) "Ключ OpenRouter: нет, нужен вход"
        else "Ключ OpenRouter: есть, лимит расходов $0.5"
        engineLine.text = "Движок: " + EngineService.status
        primary.text = when {
            busy -> "Подождите…"
            !has -> "Войти и открыть OpenCode"
            else -> "Открыть OpenCode"
        }
        primary.isEnabled = !busy
        ui.postDelayed({ tick() }, 1000)
    }

    private fun onPrimary() {
        if (busy) return
        thread { flow() }
    }

    private fun setNote(s: String) = runOnUiThread { note.text = s }

    private fun signInFlow(force: Boolean): Boolean {
        if (busy) return false
        if (!force && Engine.hasKey(this)) return true
        busy = true
        try {
            setNote("Откроется сайт OpenRouter: войдите и нажмите Authorize, потом вернитесь сюда.")
            // пока открыт браузер, приложение в фоне: служба переднего плана сохраняет доступ в сеть
            try { startForegroundService(Intent(this, DiagService::class.java)) } catch (_: Throwable) {}
            var noLimit = false
            val ok = Engine.signIn(this,
                onUrl = { url -> runOnUiThread { try { startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url))) } catch (_: Throwable) { setNote("Не удалось открыть браузер.") } } },
                onLine = { if (it.startsWith("NOLIMIT")) noLimit = true })
            startService(Intent(this, DiagService::class.java).setAction(DiagService.ACTION_STOP))
            setNote(when {
                ok -> ""
                noLimit -> "Ключ без лимита расходов не сохранён. Войдите ещё раз и не меняйте лимит $0.5 на сайте OpenRouter."
                else -> "Вход не удался. Нажмите кнопку ещё раз."
            })
            return ok
        } finally {
            busy = false
        }
    }

    private fun flow() {
        if (!Engine.hasKey(this) && !signInFlow(force = false)) return
        busy = true
        try {
            if (!EngineService.running) {
                setNote("Запускаю движок…")
                EngineService.status = "запускается" // иначе цикл ниже примет ошибку прошлого запуска за нынешнюю
                startForegroundService(Intent(this, EngineService::class.java))
                val deadline = System.currentTimeMillis() + 100_000
                while (!EngineService.running && System.currentTimeMillis() < deadline) {
                    if (EngineService.status.startsWith("роутер не запустился") || EngineService.status.startsWith("OpenCode завершился") || EngineService.status.startsWith("ошибка")) break
                    Thread.sleep(500)
                }
            }
            if (EngineService.running) { setNote(""); runOnUiThread { startActivity(Intent(this, WebActivity::class.java)) } }
            else setNote("Движок не запустился: ${EngineService.status}")
        } finally {
            busy = false
        }
    }

    private fun dp(v: Int) = (v * resources.displayMetrics.density).toInt()

    private fun text(s: String, size: Float, color: Int, bold: Boolean = false, top: Int = 0) = TextView(this).apply {
        text = s; textSize = size; setTextColor(color)
        if (bold) typeface = Typeface.DEFAULT_BOLD
        layoutParams = lp(top = top)
    }

    private fun button(s: String, color: Int, onClick: () -> Unit) = Button(this).apply {
        text = s; isAllCaps = false; textSize = 16f; setTextColor(Color.WHITE)
        setBackgroundColor(color)
        setOnClickListener { onClick() }
    }

    private fun lp(top: Int = 0, h: Int = LinearLayout.LayoutParams.WRAP_CONTENT) =
        LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, if (h > 0) dp(h) else h).apply { topMargin = dp(top) }
}
