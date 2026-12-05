package org.steamworkers.diag

import android.Manifest
import android.app.Activity
import android.app.AlertDialog
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Color
import android.graphics.Typeface
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.view.Gravity
import android.view.View
import android.widget.Button
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.ScrollView
import android.widget.TextView
import java.io.File

/**
 * Главный экран: одна главная кнопка. Всё, что меняется, берётся из [Flows] и [EngineService] и перерисовывается в
 * [render]: вход, запуск движка и открытие OpenCode идут по порядку.
 */
class MainActivity : Activity() {
    private val ui = Handler(Looper.getMainLooper())
    private val tick = object : Runnable {
        override fun run() {
            render()
            ui.postDelayed(this, 500)
        }
    }

    private lateinit var keyValue: TextView
    private lateinit var engineValue: TextView
    private lateinit var changeKey: Button
    private lateinit var stop: Button
    private lateinit var progress: ProgressBar
    private lateinit var steps: TextView
    private lateinit var primary: Button
    private lateinit var signInActions: LinearLayout
    private lateinit var note: TextView
    private lateinit var preview: Button
    private lateinit var previewHint: TextView
    private lateinit var gitHeader: TextView
    private lateinit var gitWarning: TextView
    private val gitRows = mutableMapOf<String, GitRow>()
    private val gitHosts = listOf("github" to "GitHub", "gitlab" to "GitLab")
    /** Служба, карточку кода которой уже прокрутили на глаза. */
    private var scrolledTo = ""

    private class GitRow(val box: View, val value: TextView, val action: Button, val panel: View, val hint: TextView, val code: TextView, val copy: Button, val open: Button)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val col = column(padding = 20)
        col.addView(label("Cosmo Coder", 26f, bold = true))
        col.addView(label("Напишите словами, что нужно, и нейросеть напишет код прямо на телефоне. Нейросети бесплатные и меняются сами.", 15f, Palette.muted), row(top = 6))

        val card = column(padding = 14, fill = Palette.card)
        changeKey = styledButton("Сменить вход", ButtonKind.TEXT) { Flows.signInOpenRouter(this); render() }
        stop = styledButton("Выключить", ButtonKind.TEXT) { stopEngine() }
        keyValue = label("", 16f)
        engineValue = label("", 16f)
        card.addView(statusRow("Ключ OpenRouter", keyValue, changeKey))
        card.addView(statusRow("OpenCode", engineValue, stop), row(top = 10))
        progress = ProgressBar(this, null, android.R.attr.progressBarStyleHorizontal).apply { isIndeterminate = true }
        card.addView(progress, row(top = 6))
        col.addView(card, row(top = 18))

        steps = label(
            "1. Нажмите кнопку ниже: откроется сайт OpenRouter (на английском).\n" +
                "2. Войдите и нажмите «Authorize». Лимит $0.5 уже стоит, не меняйте его: это защита от списаний. Карта не нужна.\n" +
                "3. Вернитесь сюда: OpenCode откроется сам.", 14f, Palette.muted)
        col.addView(steps, row(top = 16))

        primary = styledButton("Открыть OpenCode", ButtonKind.FILLED) { onPrimary() }.apply { textSize = 18f }
        col.addView(primary, row(top = 16, height = 64))

        signInActions = LinearLayout(this).apply {
            addView(styledButton("Открыть страницу снова", ButtonKind.OUTLINED) {
                if (Flows.openRouterUrl.isNotEmpty()) Flows.openBrowser(this@MainActivity, Flows.openRouterUrl)
            }, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f))
            addView(styledButton("Отменить", ButtonKind.TEXT) { Flows.cancelOpenRouter() })
        }
        col.addView(signInActions, row(top = 8))

        note = label("", 14f)
        col.addView(note, row(top = 10))
        col.addView(label("Всё, что вы пишете нейросети, уходит бесплатным сервисам, и они могут это хранить. Не вводите пароли, личные данные и чужие секреты.", 13f, Palette.quiet), row(top = 10))

        preview = styledButton("Предпросмотр сайта", ButtonKind.OUTLINED) { PreviewActivity.open(this) }
        col.addView(preview, row(top = 20))
        previewHint = label("Сначала нажмите «Открыть OpenCode».", 13f, Palette.quiet)
        col.addView(previewHint, row(top = 4))
        col.addView(label("Лучше всего получаются сайты и код приложений Android. Сайт сразу виден в предпросмотре, а собрать APK на самом телефоне нельзя.", 13f, Palette.light), row(top = 10))

        gitHeader = label("GitHub и GitLab · необязательно", 15f, bold = true)
        col.addView(gitHeader, row(top = 26))
        gitWarning = label("Нейросеть на этом устройстве может прочитать этот доступ и менять любые ваши репозитории. Подключайте, только если готовы к этому.", 13f, Palette.light)
        col.addView(gitWarning, row(top = 4))
        for ((host, title) in gitHosts) col.addView(gitRow(host, title), row(top = 8))

        col.addView(styledButton("Отправить журнал ошибок", ButtonKind.TEXT) { shareLog() }, row(top = 20))

        val scroll = ScrollView(this).apply { background = Starfield(resources.displayMetrics.density); addView(col) }
        setContentView(scroll)
        scroll.padForSystemBars()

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

    /** Что делала служба движка: чтобы человек мог переслать это вместе с жалобой. */
    private fun shareLog() {
        val engine = File(filesDir, "engine.log").takeIf { it.exists() }?.readText()?.takeLast(8_000) ?: ""
        val version = packageManager.getPackageInfo(packageName, 0).versionName
        val text = "Cosmo Coder $version, Android ${Build.VERSION.RELEASE}\n--- движок: ${EngineService.status}\n$engine"
        startActivity(Intent.createChooser(Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, text), "Отправить журнал"))
    }

    override fun onResume() {
        super.onResume()
        Flows.refreshGit(this)
        ui.removeCallbacks(tick)
        tick.run()
    }

    override fun onPause() {
        ui.removeCallbacks(tick)
        super.onPause()
    }

    private fun statusRow(title: String, value: TextView, action: Button): LinearLayout {
        val line = LinearLayout(this)
        line.orientation = LinearLayout.HORIZONTAL
        line.gravity = Gravity.CENTER_VERTICAL
        val texts = column()
        texts.addView(label(title, 13f, Palette.quiet))
        texts.addView(value)
        line.addView(texts, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f))
        line.addView(action)
        return line
    }

    private fun gitRow(host: String, title: String): View {
        val box = column(padding = 14, fill = Palette.card)
        val value = label("", 14f, Palette.quiet)
        val action = styledButton("Подключить", ButtonKind.TEXT) { onGit(host, title) }
        val head = LinearLayout(this)
        head.orientation = LinearLayout.HORIZONTAL
        head.gravity = Gravity.CENTER_VERTICAL
        val texts = column()
        texts.addView(label(title, 16f))
        texts.addView(value)
        head.addView(texts, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f))
        head.addView(action)
        box.addView(head)

        // карточка входа по коду
        val panel = column()
        val hint = label("", 14f, Palette.muted)
        val code = label("", 30f, bold = true)
        code.typeface = Typeface.MONOSPACE
        code.setTextIsSelectable(true)
        code.gravity = Gravity.CENTER_HORIZONTAL
        val copy = styledButton("Скопировать код", ButtonKind.OUTLINED) { Flows.gitFlow?.code?.takeIf { it.isNotEmpty() }?.let { Flows.copy(this, it) } }
        val open = styledButton("Открыть страницу", ButtonKind.OUTLINED) { Flows.gitFlow?.url?.takeIf { it.isNotEmpty() }?.let { Flows.openBrowser(this, it) } }
        panel.addView(code, row(top = 8))
        panel.addView(hint, row(top = 6))
        panel.addView(open, row(top = 10))
        panel.addView(copy, row(top = 8))
        panel.addView(styledButton("Отменить вход", ButtonKind.TEXT) { Flows.cancelGit() }, row(top = 4))
        box.addView(panel)

        gitRows[host] = GitRow(box, value, action, panel, hint, code, copy, open)
        return box
    }

    private fun onGit(host: String, title: String) {
        val login = Flows.git?.get(host)?.login
        if (login == null) {
            Flows.connectGit(this, host, title)
            render()
            return
        }
        val other = if (host == "github") "на странице GitHub нажмите «Use a different account»."
        else "сначала выйдите из GitLab в браузере, иначе войдёт тот же аккаунт."
        AlertDialog.Builder(this)
            .setTitle("$title: $login")
            .setMessage("Сменить аккаунт: нынешний вход забудется сразу; $other\n\nОтключить: приложение забудет доступ. Полностью отозвать его можно в настройках $title.")
            .setPositiveButton("Сменить аккаунт") { _, _ -> Flows.disconnectGit(this, host, title, signInAgain = true) }
            .setNeutralButton("Отключить") { _, _ -> Flows.disconnectGit(this, host, title, signInAgain = false) }
            .setNegativeButton("Закрыть", null)
            .show()
    }

    private fun onPrimary() {
        Flows.wantAgent = true
        Flows.engineAsked = false
        Flows.note = null
        if (!Engine.hasKey(this)) Flows.signInOpenRouter(this)
        render()
    }

    private fun stopEngine() {
        Flows.wantAgent = false
        startService(Intent(this, EngineService::class.java).setAction(EngineService.ACTION_STOP))
    }

    /** Доводит «Открыть OpenCode» до конца: вызывается только пока экран на виду, поэтому окно из фона не открывается. */
    private fun continueToAgent(hasKey: Boolean) {
        if (!Flows.wantAgent || Flows.openRouterBusy || !hasKey) return
        if (EngineService.phase == EnginePhase.RUNNING) {
            Flows.wantAgent = false
            startActivity(Intent(this, WebActivity::class.java))
        } else if (!Flows.engineAsked) {
            Flows.engineAsked = true
            EngineService.clearProblem()
            startForegroundService(Intent(this, EngineService::class.java))
        } else if (EngineService.phase == EnginePhase.FAILED) {
            Flows.wantAgent = false
        }
    }

    private fun render() {
        val hasKey = Engine.hasKey(this)
        val noLimit = Engine.lastSignIn(this).startsWith("NOLIMIT")
        val phase = EngineService.phase
        val starting = phase == EnginePhase.STARTING
        val signingIn = Flows.openRouterBusy

        keyValue.text = when {
            noLimit -> "без лимита, не используется"
            hasKey -> "есть · лимит $0.5"
            else -> "нет, нужен вход"
        }
        changeKey.visibility = shown(hasKey && !signingIn)
        changeKey.isEnabled = Flows.gitFlow == null
        engineValue.text = when (phase) {
            EnginePhase.STOPPED -> "выключен"
            EnginePhase.STARTING -> "включается…"
            EnginePhase.RUNNING -> "готов"
            EnginePhase.FAILED -> "не включился"
        }
        engineValue.setTextColor(
            when (phase) {
                EnginePhase.RUNNING -> Palette.ok
                EnginePhase.FAILED -> Palette.error
                else -> Color.WHITE
            })
        stop.visibility = shown(starting || phase == EnginePhase.RUNNING)
        progress.visibility = shown(starting || signingIn)
        steps.visibility = shown(!hasKey)

        primary.text = when {
            signingIn -> "Жду вход на сайте…"
            starting -> "Подождите…"
            !hasKey -> "Войти и открыть OpenCode"
            else -> "Открыть OpenCode"
        }
        primary.isEnabled = !signingIn && !starting && (hasKey || Flows.gitFlow == null)
        signInActions.visibility = shown(signingIn)

        val message = if (phase == EnginePhase.FAILED && !signingIn) Flows.Note(EngineService.problem, error = true) else Flows.note
        note.visibility = shown(!message?.text.isNullOrEmpty())
        val messageText = message?.text ?: ""
        if (note.text.toString() != messageText) note.text = messageText
        note.setTextColor(if (message?.error == true) Palette.error else Palette.muted)

        preview.isEnabled = phase == EnginePhase.RUNNING
        previewHint.visibility = shown(phase != EnginePhase.RUNNING)

        renderGit()
        continueToAgent(hasKey)
    }

    private fun renderGit() {
        val states = Flows.git
        val flow = Flows.gitFlow
        if (flow == null) scrolledTo = ""
        var any = false
        for ((host, title) in gitHosts) {
            val r = gitRows[host] ?: continue
            val state = states?.get(host)
            val login = state?.login
            val here = flow != null && flow.host == host
            val visible = here || (state != null && (state.ready || login != null))
            r.box.visibility = shown(visible)
            if (!visible) continue
            any = true
            val result = Flows.gitResult[host]
            val line = when {
                here -> "идёт вход…"
                result != null && result.error -> result.text
                login != null && result != null -> "$login\n${result.text}"
                login != null -> login
                else -> "не подключён"
            }
            if (r.value.text.toString() != line) r.value.text = line
            r.value.setTextColor(if (!here && result?.error == true) Palette.error else Palette.quiet)
            r.action.text = if (login != null) "Сменить" else "Подключить"
            r.action.visibility = shown(!here)
            r.action.isEnabled = !Flows.busy && EngineService.phase != EnginePhase.STARTING
            r.panel.visibility = shown(here)
            if (flow != null && flow.host == host) {
                val haveCode = flow.code.isNotEmpty()
                r.code.visibility = shown(haveCode)
                if (r.code.text.toString() != flow.code) r.code.text = flow.code // не сбивать выделение
                val hint = if (haveCode) {
                    "Код скопирован. Если сайт $title спросит код, вставьте его, подтвердите доступ и вернитесь сюда. Жду подтверждения…"
                } else "Получаю код…"
                if (r.hint.text.toString() != hint) r.hint.text = hint
                r.copy.visibility = shown(haveCode)
                r.open.visibility = shown(flow.url.isNotEmpty())
                if (haveCode && scrolledTo != host) {
                    scrolledTo = host
                    r.box.post { r.box.requestRectangleOnScreen(android.graphics.Rect(0, 0, r.box.width, r.box.height), false) }
                }
            }
        }
        gitHeader.visibility = shown(any)
        gitWarning.visibility = shown(any)
    }

    private fun shown(yes: Boolean) = if (yes) View.VISIBLE else View.GONE
}
