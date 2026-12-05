package org.steamworkers.diag

import android.annotation.SuppressLint
import android.app.Activity
import android.app.AlertDialog
import android.os.Bundle
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.PopupMenu
import android.widget.Toast
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import android.util.Base64
import org.json.JSONObject
import java.io.ByteArrayInputStream
import java.net.HttpURLConnection
import java.net.URL
import kotlin.concurrent.thread

/** Окно OpenCode: показывает веб-интерфейс сервера, который работает на этом же телефоне. */
class WebActivity : Activity() {
    private lateinit var web: WebView

    @SuppressLint("SetJavaScriptEnabled")
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        java.io.File(filesDir, "web.log").delete() // прежние сборки записывали сюда адреса страниц
        web = WebView(this)
        web.settings.javaScriptEnabled = true
        web.settings.domStorageEnabled = true
        web.settings.cacheMode = WebSettings.LOAD_DEFAULT
        web.setBackgroundColor(Palette.bg)
        web.webViewClient = object : WebViewClient() {
            override fun onPageFinished(view: WebView, url: String?) {
                // тема Cosmo Coder лежит среди тем самого OpenCode (см. сборку); на странице входа не трогаем
                if (url != null && url.startsWith("http://127.0.0.1:") && !url.contains("/auth/connect/")) view.evaluateJavascript(SELECT_THEME, null)
            }

            // в этом окне только OpenCode: прочие ссылки по нажатию открывает браузер
            override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
                if (request.url.toString().startsWith("http://127.0.0.1:${EngineService.ocPort}/")) return false
                openOutside(this@WebActivity, request)
                return true
            }

            override fun shouldInterceptRequest(view: WebView, request: WebResourceRequest): WebResourceResponse? =
                if (otherLocalServer(request.url.host, request.url.port, EngineService.ocPort))
                    WebResourceResponse("text/plain", "utf-8", 403, "Forbidden", emptyMap(), ByteArrayInputStream(ByteArray(0)))
                else null
        }
        // отступы под строкой состояния, вырезом и клавиатурой ставим на контейнер: сам WebView их не применяет
        val frame = FrameLayout(this)
        frame.setBackgroundColor(Palette.bg)
        frame.addView(web, FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT))
        // кнопка меню поверх окна OpenCode (справа сверху): новый проект и предпросмотр сайта
        val pv = android.widget.Button(this).apply {
            text = "Меню"
            setTextColor(0xFFFFFFFF.toInt())
            setBackgroundColor(Palette.accent)
            textSize = 14f
            isAllCaps = false
            minHeight = dp(48)
            minimumHeight = dp(48)
            setPadding(dp(12), 0, dp(12), 0)
            alpha = 0.88f
            setOnClickListener { anchor ->
                PopupMenu(this@WebActivity, anchor).apply {
                    menu.add(0, MENU_PROJECT, 0, "Новый проект")
                    menu.add(0, MENU_PREVIEW, 1, "Предпросмотр сайта")
                    setOnMenuItemClickListener {
                        if (it.itemId == MENU_PROJECT) askNewProject() else PreviewActivity.open(this@WebActivity)
                        true
                    }
                }.show()
            }
        }
        frame.addView(pv, FrameLayout.LayoutParams(FrameLayout.LayoutParams.WRAP_CONTENT, FrameLayout.LayoutParams.WRAP_CONTENT, android.view.Gravity.END or android.view.Gravity.TOP).apply {
            topMargin = (6 * resources.displayMetrics.density).toInt(); rightMargin = (6 * resources.displayMetrics.density).toInt()
        })
        setContentView(frame)
        frame.padForSystemBars(keyboard = true)
        if (EngineService.running && EngineService.temporaryPort) {
            Toast.makeText(this, "Обычный порт занят: настройки вида на этот раз по умолчанию.", Toast.LENGTH_LONG).show()
        }
        if (EngineService.running) pairAndLoad()
        else showMessage("OpenCode выключен", "Вернитесь назад и нажмите «Открыть OpenCode».")
    }

    // loadDataWithBaseURL, а не loadData: тот обрывает страницу на первом знаке «#»
    private fun showMessage(title: String, text: String) =
        web.loadDataWithBaseURL(null, "<body style='background:#0B0E1A;color:#F2F4FF'><h3>$title</h3><p>$text</p></body>", "text/html", "utf-8", null)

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
                runOnUiThread { showMessage("Не получилось войти в OpenCode", "Вернитесь назад и откройте OpenCode ещё раз.") }
            }
        }
    }

    /** При первом запуске создаём пустую сессию в рабочей папке: тогда проект появляется в интерфейсе без ручного добавления. */
    private fun ensureFirstSession(port: Int) {
        val marker = java.io.File(filesDir, ".first-session")
        if (marker.exists()) return
        if (createSession(port, null) != null) marker.writeText("1")
    }

    /** Новая сессия в папке (null — рабочая папка). Возвращает её номер. Вызывать не из потока экрана. */
    private fun createSession(port: Int, directory: String?): String? = try {
        val c = URL("http://127.0.0.1:$port/api/session").openConnection() as HttpURLConnection
        c.requestMethod = "POST"
        c.connectTimeout = 3000
        c.readTimeout = 8000
        c.doOutput = true
        c.setRequestProperty("Content-Type", "application/json")
        c.setRequestProperty("Authorization", "Basic " + Base64.encodeToString("opencode:${EngineService.password}".toByteArray(), Base64.NO_WRAP))
        val body = JSONObject()
        if (directory != null) body.put("location", JSONObject().put("directory", directory))
        c.outputStream.use { it.write(body.toString().toByteArray()) }
        if (c.responseCode in 200..299) JSONObject(c.inputStream.bufferedReader().readText()).getJSONObject("data").getString("id") else null
    } catch (_: Throwable) { null }

    /** Веб-окно OpenCode само папки не создаёт: имя спрашиваем здесь. */
    private fun askNewProject() {
        if (!EngineService.running) {
            Toast.makeText(this, "Сначала включите OpenCode на главном экране.", Toast.LENGTH_LONG).show()
            return
        }
        val input = EditText(this).apply {
            hint = "Например: мой сайт"
            setSingleLine()
        }
        AlertDialog.Builder(this)
            .setTitle("Новый проект")
            .setView(input)
            .setPositiveButton("Создать") { _, _ -> openNewProject(input.text.toString()) }
            .setNegativeButton("Отмена", null)
            .show()
    }

    private fun openNewProject(name: String) {
        val port = EngineService.ocPort
        thread {
            val (path, error) = Engine.newProject(this, name)
            val id = path?.let { createSession(port, it) }
            runOnUiThread {
                if (id == null) {
                    Toast.makeText(this, error ?: "Папка создана, но OpenCode не открыл проект. Попробуйте ещё раз.", Toast.LENGTH_LONG).show()
                } else {
                    // так же, как адреса строит сам веб-интерфейс OpenCode: адрес сервера в base64url
                    val origin = "http://127.0.0.1:$port"
                    val server = Base64.encodeToString(origin.toByteArray(), Base64.URL_SAFE or Base64.NO_PADDING or Base64.NO_WRAP)
                    web.loadUrl("$origin/server/$server/session/$id")
                }
            }
        }
    }

    private companion object {
        const val MENU_PROJECT = 1
        const val MENU_PREVIEW = 2

        /** Включает тему один раз: что человек потом выберет в настройках OpenCode, не перебиваем. */
        const val SELECT_THEME = "(function(){try{var s=localStorage;if(s.getItem('cosmo-coder-theme-applied'))return;" +
            "s.setItem('opencode-theme-id','cosmo-coder');s.setItem('opencode-color-scheme','dark');" +
            "s.setItem('cosmo-coder-theme-applied','1');location.reload()}catch(e){}})()"
    }

    @Deprecated("Deprecated in Java")
    override fun onBackPressed() {
        if (::web.isInitialized && web.canGoBack()) web.goBack() else super.onBackPressed()
    }
}
