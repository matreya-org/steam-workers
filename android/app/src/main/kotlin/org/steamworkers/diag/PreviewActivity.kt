package org.steamworkers.diag

import android.annotation.SuppressLint
import android.app.Activity
import android.content.Intent
import android.graphics.Color
import android.net.Uri
import android.os.Bundle
import android.view.KeyEvent
import android.view.inputmethod.EditorInfo
import android.webkit.WebResourceRequest
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.Toast

/**
 * Предпросмотр сайтов: показывает рабочую папку (через локальный сервер приложения) или любой порт на этом телефоне,
 * например сервер, который нейросеть запустила сама. Адреса вне 127.0.0.1 открываются во внешнем браузере.
 */
class PreviewActivity : Activity() {
    private lateinit var web: WebView
    private lateinit var address: EditText

    @SuppressLint("SetJavaScriptEnabled")
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val bg = Color.parseColor("#1B1B1B")
        window.statusBarColor = bg
        // тема окна светлая, а полоса сверху тёмная: значки в строке состояния должны остаться светлыми
        window.decorView.systemUiVisibility = window.decorView.systemUiVisibility and android.view.View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR.inv()
        web = WebView(this)
        web.settings.javaScriptEnabled = true
        web.settings.domStorageEnabled = true
        web.settings.allowFileAccess = false
        web.settings.allowContentAccess = false
        web.webViewClient = object : WebViewClient() {
            override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
                val u = request.url
                if (u.host == "localhost") { view.loadUrl(u.buildUpon().encodedAuthority(authority(u)).build().toString()); return true }
                if (u.host == "127.0.0.1") return false
                try { startActivity(Intent(Intent.ACTION_VIEW, u)) } catch (_: Throwable) {}
                return true
            }

            override fun doUpdateVisitedHistory(view: WebView, url: String?, isReload: Boolean) {
                if (url != null && !address.hasFocus()) address.setText(shown(url))
            }
        }

        address = EditText(this).apply {
            setTextColor(Color.WHITE)
            setHintTextColor(Color.parseColor("#888888"))
            hint = "порт или адрес на этом телефоне"
            textSize = 15f
            isSingleLine = true
            imeOptions = EditorInfo.IME_ACTION_GO
            setOnEditorActionListener { _, id, ev ->
                if (id == EditorInfo.IME_ACTION_GO || (ev != null && ev.keyCode == KeyEvent.KEYCODE_ENTER)) { go(text.toString()); true } else false
            }
        }
        val bar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            setBackgroundColor(bg)
            setPadding(dp(8), dp(4), dp(8), dp(4))
            addView(barButton("←", "Назад") { if (web.canGoBack()) web.goBack() else finish() })
            addView(address, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f))
            addView(barButton("⟳", "Обновить") { web.reload() })
            addView(barButton("✕", "Закрыть") { finish() })
        }
        val col = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(bg)
            addView(bar, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT))
            addView(web, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, 0, 1f))
        }
        setContentView(col)
        col.padForSystemBars(keyboard = true)

        if (EngineService.running && EngineService.previewPort != 0) {
            web.loadUrl("http://127.0.0.1:${EngineService.previewPort}/__open?t=${EngineService.previewToken}")
        } else {
            web.loadData("<h3>OpenCode выключен</h3><p>Вернитесь назад и нажмите «Открыть OpenCode».</p>", "text/html; charset=utf-8", "utf-8")
        }
    }

    private fun authority(u: Uri) = "127.0.0.1" + (if (u.port != -1) ":${u.port}" else "")

    /** Путь внутри рабочей папки показываем коротко, без порта и ключа. */
    private fun shown(url: String): String {
        val u = Uri.parse(url)
        return if (u.port == EngineService.previewPort) (u.encodedPath ?: "/") else url
    }

    /** Принимает: номер порта ("3000"), путь рабочей папки ("/mysite/") или адрес вида http://127.0.0.1:3000/. */
    private fun go(raw: String) {
        val t = raw.trim()
        val url = when {
            t.isEmpty() -> return
            t.all { it.isDigit() } -> "http://127.0.0.1:$t/"
            t.startsWith("/") -> "http://127.0.0.1:${EngineService.previewPort}$t"
            else -> {
                val withScheme = if (t.contains("://")) t else "http://$t"
                val u = Uri.parse(withScheme)
                if (u.host != "127.0.0.1" && u.host != "localhost") {
                    Toast.makeText(this, "Здесь открываются только адреса на этом телефоне (127.0.0.1)", Toast.LENGTH_LONG).show()
                    return
                }
                u.buildUpon().encodedAuthority(authority(u)).build().toString()
            }
        }
        address.clearFocus()
        web.loadUrl(url)
    }

    private fun barButton(label: String, spoken: String, onClick: () -> Unit) = Button(this).apply {
        text = label
        contentDescription = spoken
        textSize = 20f
        setTextColor(Color.WHITE)
        setBackgroundColor(Color.TRANSPARENT)
        minWidth = dp(48)
        minimumWidth = dp(48)
        minHeight = dp(48)
        minimumHeight = dp(48)
        setOnClickListener { onClick() }
    }

    @Deprecated("Deprecated in Java")
    override fun onBackPressed() {
        if (web.canGoBack()) web.goBack() else super.onBackPressed()
    }
}
