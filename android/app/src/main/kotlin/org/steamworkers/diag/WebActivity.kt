package org.steamworkers.diag

import android.annotation.SuppressLint
import android.app.Activity
import android.os.Bundle
import android.view.WindowInsets
import android.widget.FrameLayout
import android.webkit.HttpAuthHandler
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import android.util.Base64
import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.URL
import kotlin.concurrent.thread

/** Окно OpenCode: показывает веб-интерфейс сервера, который работает на этом же телефоне. */
class WebActivity : Activity() {
    private lateinit var web: WebView

    @SuppressLint("SetJavaScriptEnabled")
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        web = WebView(this)
        web.settings.javaScriptEnabled = true
        web.settings.domStorageEnabled = true
        web.settings.cacheMode = WebSettings.LOAD_DEFAULT
        web.webViewClient = object : WebViewClient() {
            override fun doUpdateVisitedHistory(view: WebView, url: String?, isReload: Boolean) {
                try { java.io.File(filesDir, "web.log").appendText("${System.currentTimeMillis() / 1000} ${url?.replace(Regex("/auth/connect/[A-Za-z0-9_-]+"), "/auth/connect/…")}\n") } catch (_: Throwable) {}
            }

            override fun onReceivedHttpAuthRequest(view: WebView, handler: HttpAuthHandler, host: String?, realm: String?) {
                handler.proceed("opencode", EngineService.password)
            }
        }
        // отступы под строкой состояния, вырезом и клавиатурой ставим на контейнер: сам WebView их не применяет
        val frame = FrameLayout(this)
        frame.setBackgroundColor(0xFFF8F8F8.toInt())
        frame.addView(web, FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT))
        // кнопка предпросмотра сайтов поверх окна OpenCode (справа внизу, не закрывает поле ввода)
        val pv = android.widget.Button(this).apply {
            text = "Предпросмотр"
            setTextColor(0xFFFFFFFF.toInt())
            setBackgroundColor(0xFF005C80.toInt())
            textSize = 11f
            isAllCaps = false
            minHeight = 0
            minimumHeight = 0
            setPadding((8 * resources.displayMetrics.density).toInt(), 0, (8 * resources.displayMetrics.density).toInt(), 0)
            alpha = 0.88f
            setOnClickListener { startActivity(android.content.Intent(this@WebActivity, PreviewActivity::class.java)) }
        }
        frame.addView(pv, FrameLayout.LayoutParams(FrameLayout.LayoutParams.WRAP_CONTENT, FrameLayout.LayoutParams.WRAP_CONTENT, android.view.Gravity.END or android.view.Gravity.TOP).apply {
            topMargin = (6 * resources.displayMetrics.density).toInt(); rightMargin = (6 * resources.displayMetrics.density).toInt()
        })
        setContentView(frame)
        frame.setOnApplyWindowInsetsListener { v, insets ->
            val b = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout() or WindowInsets.Type.ime())
            v.setPadding(b.left, b.top, b.right, b.bottom)
            insets
        }
        if (EngineService.running) pairAndLoad()
        else web.loadData("<h3>Движок не запущен</h3><p>Вернитесь и нажмите «Движок: старт».</p>", "text/html; charset=utf-8", "utf-8")
    }

    /** Входим без пароля: просим у сервера одноразовый код сопряжения и открываем ссылку входа (браузер получает сессионный cookie). */
    private fun pairAndLoad() {
        val port = EngineService.ocPort
        thread {
            try {
                val c = URL("http://127.0.0.1:$port/api/pair").openConnection() as HttpURLConnection
                c.requestMethod = "POST"
                c.connectTimeout = 3000
                c.readTimeout = 5000
                c.doOutput = true
                c.setRequestProperty("Content-Type", "application/json")
                c.setRequestProperty("Authorization", "Basic " + Base64.encodeToString("opencode:${EngineService.password}".toByteArray(), Base64.NO_WRAP))
                c.outputStream.use { it.write("{}".toByteArray()) }
                val code = JSONObject(c.inputStream.bufferedReader().readText()).getString("code")
                ensureFirstSession(port)
                runOnUiThread { web.loadUrl("http://127.0.0.1:$port/auth/connect/$code") }
            } catch (e: Throwable) {
                runOnUiThread { web.loadUrl("http://127.0.0.1:$port/") }
            }
        }
    }

    /** При первом запуске создаём пустую сессию в рабочей папке: тогда проект появляется в интерфейсе без ручного добавления. */
    private fun ensureFirstSession(port: Int) {
        val marker = java.io.File(filesDir, ".first-session")
        if (marker.exists()) return
        try {
            val c = URL("http://127.0.0.1:$port/api/session").openConnection() as HttpURLConnection
            c.requestMethod = "POST"
            c.connectTimeout = 3000
            c.readTimeout = 8000
            c.doOutput = true
            c.setRequestProperty("Content-Type", "application/json")
            c.setRequestProperty("Authorization", "Basic " + Base64.encodeToString("opencode:${EngineService.password}".toByteArray(), Base64.NO_WRAP))
            c.outputStream.use { it.write("{}".toByteArray()) }
            if (c.responseCode in 200..299) marker.writeText("1")
        } catch (_: Throwable) {}
    }

    @Deprecated("Deprecated in Java")
    override fun onBackPressed() {
        if (::web.isInitialized && web.canGoBack()) web.goBack() else super.onBackPressed()
    }
}
