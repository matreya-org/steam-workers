package org.steamworkers.diag

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.widget.Toast
import java.util.concurrent.ConcurrentHashMap
import kotlin.concurrent.thread

/**
 * Входы (OpenRouter, GitHub, GitLab) и желание открыть OpenCode. Живут в процессе, а не в экране: поворот телефона и
 * возврат из браузера их не теряют, экран только рисует это состояние. Одновременно идёт один вход.
 */
object Flows {
    data class Note(val text: String, val error: Boolean = false)
    data class GitFlow(val host: String, val code: String = "", val url: String = "")

    private val main = Handler(Looper.getMainLooper())

    @Volatile var openRouterBusy = false
        private set
    @Volatile var openRouterUrl = ""
        private set
    @Volatile private var openRouterCancelled = false

    /** Сообщение под главной кнопкой (вход OpenRouter). */
    @Volatile var note: Note? = null

    /** Пользователь нажал «Открыть OpenCode»: главный экран доведёт дело до конца, когда будет на виду. */
    @Volatile var wantAgent = false
    @Volatile var engineAsked = false

    @Volatile var gitFlow: GitFlow? = null
        private set
    /** null — ещё не узнавали. */
    @Volatile var git: Map<String, Engine.Git>? = null
        private set
    /** Итог последнего входа по службам: пишется в строке самой службы. */
    val gitResult = ConcurrentHashMap<String, Note>()

    val busy: Boolean get() = openRouterBusy || gitFlow != null

    @Synchronized
    fun signInOpenRouter(context: Context) {
        if (busy) return
        val c = context.applicationContext
        openRouterBusy = true
        openRouterCancelled = false
        openRouterUrl = ""
        note = Note("Откроется сайт OpenRouter: войдите, нажмите «Authorize» и вернитесь сюда.")
        thread {
            // пока открыт браузер, приложение в фоне: служба переднего плана сохраняет доступ в сеть
            keepAlive(c, true)
            var noLimit = false
            val ok = Engine.signIn(c,
                onUrl = { url -> openRouterUrl = url; main.post { openBrowser(c, url) } },
                onLine = { if (it.startsWith("NOLIMIT")) noLimit = true })
            keepAlive(c, false)
            // новый ключ: прошлый отказ движка («нужен вход») больше не относится к делу
            if (ok) EngineService.clearProblem()
            note = when {
                ok -> null
                openRouterCancelled -> Note("Вход отменён.")
                noLimit -> Note("Ключ без лимита расходов не сохранён. Войдите ещё раз и не меняйте лимит $0.5 на сайте.", error = true)
                else -> Note("Вход не удался. Проверьте интернет и попробуйте ещё раз.", error = true)
            }
            if (!ok) wantAgent = false
            openRouterUrl = ""
            openRouterBusy = false
        }
    }

    fun cancelOpenRouter() {
        openRouterCancelled = true
        Engine.cancelSignIn()
    }

    fun refreshGit(context: Context) {
        val c = context.applicationContext
        thread { git = Engine.gitStates(c) }
    }

    @Synchronized
    fun connectGit(context: Context, host: String, title: String) {
        if (busy) return
        val c = context.applicationContext
        gitResult.remove(host)
        gitFlow = GitFlow(host)
        thread {
            keepAlive(c, true)
            val error = Engine.connectGit(c, host,
                onCode = { code -> main.post {
                    gitFlow = gitFlow?.copy(code = code)
                    copy(c, code)
                    // всплывашка видна поверх браузера, а карточка с кодом — нет
                    Toast.makeText(c, "Код $code скопирован", Toast.LENGTH_LONG).show()
                } },
                onUrl = { url -> main.post {
                    gitFlow = gitFlow?.copy(url = url)
                    openBrowser(c, url)
                } })
            keepAlive(c, false)
            val states = Engine.gitStates(c)
            // после onCode и onUrl, уже стоящих в очереди главного потока
            main.post {
                git = states
                gitResult[host] = if (error == null) Note("Подключено. Скажите нейросети: «выложи проект в $title».") else Note(error, error = true)
                gitFlow = null
            }
        }
    }

    fun cancelGit() = Engine.cancelGit()

    /** Забывает доступ и, если нужно, сразу начинает новый вход. */
    fun disconnectGit(context: Context, host: String, title: String, signInAgain: Boolean) {
        val c = context.applicationContext
        gitResult.remove(host)
        thread {
            Engine.disconnectGit(c, host)
            val states = Engine.gitStates(c)
            main.post {
                git = states
                if (signInAgain) connectGit(c, host, title)
            }
        }
    }

    fun copy(c: Context, code: String) {
        (c.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager).setPrimaryClip(ClipData.newPlainText("code", code))
    }

    fun openBrowser(c: Context, url: String) {
        try {
            c.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        } catch (_: Throwable) {
            Toast.makeText(c, "Не удалось открыть браузер. Адрес: $url", Toast.LENGTH_LONG).show()
        }
    }

    private fun keepAlive(c: Context, on: Boolean) {
        try {
            if (on) c.startForegroundService(Intent(c, KeepAliveService::class.java))
            else c.startService(Intent(c, KeepAliveService::class.java).setAction(KeepAliveService.ACTION_STOP))
        } catch (_: Throwable) {}
    }
}
