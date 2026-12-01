package org.steamworkers.diag

import android.annotation.SuppressLint
import android.app.Activity
import android.os.Bundle
import android.view.WindowInsets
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
            override fun onReceivedHttpAuthRequest(view: WebView, handler: HttpAuthHandler, host: String?, realm: String?) {
                handler.proceed("opencode", EngineService.password)
            }
        }
        setContentView(web)
        web.setOnApplyWindowInsetsListener { v, insets ->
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
                runOnUiThread { web.loadUrl("http://127.0.0.1:$port/auth/connect/$code") }
            } catch (e: Throwable) {
                runOnUiThread { web.loadUrl("http://127.0.0.1:$port/") }
            }
        }
    }

    @Deprecated("Deprecated in Java")
    override fun onBackPressed() {
        if (::web.isInitialized && web.canGoBack()) web.goBack() else super.onBackPressed()
    }
}
