package org.steamworkers.diag

import android.annotation.SuppressLint
import android.app.Activity
import android.os.Bundle
import android.view.WindowInsets
import android.webkit.HttpAuthHandler
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient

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
        if (EngineService.running) web.loadUrl("http://127.0.0.1:${EngineService.ocPort}/")
        else web.loadData("<h3>Движок не запущен</h3><p>Вернитесь и нажмите «Движок: старт».</p>", "text/html; charset=utf-8", "utf-8")
    }

    @Deprecated("Deprecated in Java")
    override fun onBackPressed() {
        if (::web.isInitialized && web.canGoBack()) web.goBack() else super.onBackPressed()
    }
}
