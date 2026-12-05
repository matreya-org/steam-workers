package org.steamworkers.diag

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.Service
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import org.json.JSONObject
import java.io.File
import java.io.IOException
import java.net.InetSocketAddress
import java.net.ServerSocket
import java.security.SecureRandom
import java.util.concurrent.TimeUnit
import kotlin.concurrent.thread

/** Что сейчас с OpenCode. Экраны смотрят на это, а не разбирают текст статуса. */
enum class EnginePhase { STOPPED, STARTING, RUNNING, FAILED }

/**
 * Служба переднего плана: запускает роутер (Rust, libswrouter.so) и сервер OpenCode (Bun, libbun.so) как дочерние процессы.
 * Пароль сервера OpenCode случайный на каждый запуск и живёт только в памяти.
 */
class EngineService : Service() {
    private var router: Process? = null
    private var oc: Process? = null
    private var preview: Process? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            cancel()
            stopForeground(STOP_FOREGROUND_REMOVE)
            stopSelf()
            return START_NOT_STICKY
        }
        val nm = getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(NotificationChannel(CHANNEL, "Движок", NotificationManager.IMPORTANCE_LOW))
        val n = Notification.Builder(this, CHANNEL)
            .setContentTitle("Cosmo Coder работает")
            .setContentText("OpenCode и роутер бесплатных моделей")
            .setSmallIcon(android.R.drawable.stat_notify_sync)
            .setOngoing(true)
            .build()
        if (Build.VERSION.SDK_INT >= 34) startForeground(2, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE) else startForeground(2, n)
        val gen = synchronized(lock) {
            if (phase == EnginePhase.STARTING || phase == EnginePhase.RUNNING) null
            else {
                killProcesses()
                phase = EnginePhase.STARTING
                problem = ""
                status = "запускается"
                ++generation
            }
        }
        if (gen != null) thread { startEngine(gen) }
        return START_NOT_STICKY
    }

    private fun log(msg: String) {
        status = msg
        File(filesDir, "engine.log").appendText("${System.currentTimeMillis() / 1000} $msg\n")
    }

    private fun freePort(): Int = ServerSocket(0).use { it.localPort }

    private fun isFree(port: Int): Boolean = try {
        ServerSocket().use { it.reuseAddress = true; it.bind(InetSocketAddress("127.0.0.1", port)) }
        true
    } catch (_: IOException) { false }

    /**
     * Настройки вида OpenCode лежат в памяти браузера, привязанной к порту: порт выбираем один раз и держим.
     * Берём ниже диапазона случайных портов системы, чтобы его не заняли мимоходом.
     * Если он всё же занят, этот запуск идёт на временном порту, запомненный не меняется.
     */
    private fun webPort(): Int {
        val prefs = getSharedPreferences("sw", MODE_PRIVATE)
        var wanted = prefs.getInt("ocPort", 0)
        if (wanted == 0) {
            wanted = (20000..29999).shuffled().firstOrNull { isFree(it) } ?: return freePort()
            prefs.edit().putInt("ocPort", wanted).apply()
        }
        // прошлый запуск мог ещё не отпустить порт
        repeat(10) {
            if (isFree(wanted)) { temporaryPort = false; return wanted }
            Thread.sleep(300)
        }
        log("порт $wanted занят: этот запуск на временном порту, настройки вида будут по умолчанию")
        temporaryPort = true
        return freePort()
    }

    /** Запускает процесс и отдаёт его службе. Если пользователь уже нажал «Выключить», процесс гасится и возвращается null. */
    private fun launch(gen: Int, builder: ProcessBuilder, keep: (Process) -> Unit): Process? {
        synchronized(lock) {
            if (gen != generation) return null
            val p = builder.start()
            keep(p)
            return p
        }
    }

    private fun startEngine(gen: Int) {
        try {
            log("распаковка пакета OpenCode")
            Engine.ensureAssets(this)
            val native = applicationInfo.nativeLibraryDir

            log("запуск роутера")
            val rpb = ProcessBuilder("$native/${Engine.ROUTER}", "router")
            rpb.environment().putAll(Engine.routerEnv(this))
            rpb.redirectError(File(filesDir, "router.err"))
            val rp = launch(gen, rpb) { router = it } ?: return
            val line = rp.inputStream.bufferedReader().readLine()
            if (line == null) {
                val err = File(filesDir, "router.err").takeIf { it.exists() }?.readText()?.takeLast(300) ?: ""
                fail(gen, "роутер не запустился: $err", routerProblem(rp.waitFor(), err))
                return
            }
            val j = JSONObject(line)
            val rport = j.getInt("port")
            val rtoken = j.getString("token")

            Engine.ensureAgentNotes(this)
            val bin = Engine.binDir(this)
            previewToken = ByteArray(24).also { SecureRandom().nextBytes(it) }.joinToString("") { "%02x".format(it) }
            previewPort = freePort()
            val ppb = ProcessBuilder("$native/${Engine.BUN}", File(Engine.ocDir(this), "preview-server.js").path)
            ppb.environment().apply {
                put("HOME", Engine.ocHome(this@EngineService).path)
                put("TMPDIR", cacheDir.path)
                put("SW_ROOT", Engine.workspace(this@EngineService).path)
                put("SW_PREVIEW_PORT", previewPort.toString())
                put("SW_PREVIEW_TOKEN", previewToken)
            }
            ppb.redirectErrorStream(true)
            ppb.redirectOutput(File(filesDir, "preview.log"))
            val pp = launch(gen, ppb) { preview = it } ?: return

            password = ByteArray(24).also { SecureRandom().nextBytes(it) }.joinToString("") { "%02x".format(it) }
            ocPort = webPort()
            log("запуск OpenCode на порту $ocPort")
            val opb = ProcessBuilder("$native/${Engine.BUN}", File(Engine.ocDir(this), "steamworkers-entry.js").path)
            opb.directory(Engine.workspace(this))
            val env = opb.environment()
            env["HOME"] = Engine.ocHome(this).path
            env["TMPDIR"] = cacheDir.path
            env["PATH"] = bin.path + ":" + (System.getenv("PATH") ?: "/system/bin")
            env["OPENCODE_PASSWORD"] = password
            env["OPENCODE_DISABLE_AUTOUPDATE"] = "1"
            env["OPENCODE_FILEWATCHER_DISABLE"] = "1"
            env["OPENCODE_DISABLE_FFF"] = "1"
            env["OPENCODE_DISABLE_CLAUDE_CODE"] = "1"
            // иначе opencode.json и плагины из скачанного проекта подменяют наши настройки и выполняются сами
            env["OPENCODE_DISABLE_PROJECT_CONFIG"] = "1"
            env["OPENCODE_CONFIG_CONTENT"] = Engine.openCodeConfig(rport, rtoken, Engine.allowlistDir(this).path)
            env["SW_PORT"] = ocPort.toString()
            // чтобы команда sw в оболочке нейросети нашла подключения GitHub и GitLab
            env["STEAMWORKERS_HOME"] = Engine.swHome(this).path
            env["STEAMWORKERS_KEYSTORE"] = "file"
            opb.redirectErrorStream(true)
            opb.redirectOutput(File(filesDir, "opencode.log"))
            val op = launch(gen, opb) { oc = it } ?: return

            val deadline = System.currentTimeMillis() + 90_000
            while (System.currentTimeMillis() < deadline && gen == generation) {
                if (!op.isAlive) { fail(gen, "OpenCode завершился (код ${op.exitValue()}), см. opencode.log", PROBLEM_OTHER); return }
                // сначала слово самого сервера, что порт взял он: иначе ответить мог бы чужой, и ему ушёл бы пароль
                val listening = File(filesDir, "opencode.log").let { it.exists() && it.readText().contains("server listening on http://127.0.0.1:$ocPort") }
                if (listening && Engine.httpOk("http://127.0.0.1:$ocPort/")) {
                    synchronized(lock) {
                        if (gen != generation) return
                        phase = EnginePhase.RUNNING
                        log("готово: OpenCode на порту $ocPort, роутер на порту $rport")
                    }
                    watch(gen, rp, op, pp)
                    return
                }
                Thread.sleep(500)
            }
            fail(gen, "OpenCode не ответил за 90 секунд", PROBLEM_OTHER)
        } catch (e: Throwable) {
            fail(gen, "ошибка запуска: ${e.javaClass.simpleName}: ${e.message}", PROBLEM_OTHER)
        }
    }

    /** Если один из процессов сам завершился, экран не должен продолжать показывать «готов». */
    private fun watch(gen: Int, router: Process, oc: Process, preview: Process) {
        while (gen == generation) {
            // без предпросмотра OpenCode работает дальше, но кнопка не должна вести на пустой порт
            if (previewPort != 0 && !preview.isAlive) {
                previewPort = 0
                log("предпросмотр выключился, см. preview.log")
            }
            if (!router.isAlive || !oc.isAlive) {
                // роутер сам останавливается, если расход по ключу вырос (код 5)
                val spent = !router.isAlive && router.exitValue() == 5
                fail(gen, "процесс движка неожиданно завершился", if (spent) routerProblem(5, "") else "OpenCode неожиданно выключился. Нажмите «Открыть OpenCode» ещё раз.")
                return
            }
            Thread.sleep(2000)
        }
    }

    /** Коды выхода роутера: 2 — отказ (нет ключа или лимита), 3 — сеть, 5 — предохранитель расходов. */
    private fun routerProblem(code: Int, err: String) = when {
        code == 5 -> "Работа остановлена ради безопасности: расход по ключу вырос. Проверьте ключ на сайте OpenRouter, затем нажмите «Сменить вход»."
        code == 3 -> "Нет связи с OpenRouter. Проверьте интернет и нажмите «Открыть OpenCode» ещё раз."
        code == 2 && err.contains("лимита") -> "У ключа нет лимита расходов. Нажмите «Сменить вход» и не меняйте лимит $0.5."
        code == 2 -> "Нужен вход через OpenRouter. Нажмите «Сменить вход» или «Войти и открыть OpenCode»."
        else -> PROBLEM_OTHER
    }

    private fun fail(gen: Int, diag: String, userText: String) {
        synchronized(lock) {
            if (gen != generation) return // пользователь уже выключил или запустил заново
            generation++
            log(diag)
            killProcesses()
            phase = EnginePhase.FAILED
            problem = userText
        }
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    private fun cancel() {
        synchronized(lock) {
            generation++
            killProcesses()
            phase = EnginePhase.STOPPED
            problem = ""
            status = "остановлен"
        }
    }

    private fun killProcesses() {
        // не вышедший процесс держал бы порт: добиваем, не задерживая экран
        for (p in listOfNotNull(oc, router, preview)) {
            p.destroy()
            thread { if (!p.waitFor(3, TimeUnit.SECONDS)) p.destroyForcibly() }
        }
        oc = null; router = null; preview = null
        previewPort = 0
    }

    override fun onDestroy() {
        // после неудачи (FAILED) причину оставляем на экране
        if (phase == EnginePhase.STARTING || phase == EnginePhase.RUNNING) cancel() else synchronized(lock) { killProcesses() }
        super.onDestroy()
    }

    companion object {
        const val CHANNEL = "engine"
        const val ACTION_STOP = "org.steamworkers.diag.ENGINE_STOP"
        private const val PROBLEM_OTHER = "Не получилось включить OpenCode. Нажмите «Открыть OpenCode» ещё раз; если не поможет, нажмите «Отправить журнал ошибок»."
        private val lock = Any()
        @Volatile private var generation = 0
        @Volatile var phase: EnginePhase = EnginePhase.STOPPED
        /** Что случилось и что нажать — для главного экрана (непусто только в состоянии FAILED). */
        @Volatile var problem: String = ""
        /** Подробный текст для журнала. */
        @Volatile var status: String = "остановлен"
        val running: Boolean get() = phase == EnginePhase.RUNNING
        /** Перед новой попыткой: прошлая неудача не должна считаться итогом этой. */
        fun clearProblem() {
            synchronized(lock) {
                if (phase == EnginePhase.FAILED) {
                    phase = EnginePhase.STOPPED
                    problem = ""
                    status = "остановлен"
                }
            }
        }
        @Volatile var ocPort: Int = 0
        /** Постоянный порт был занят: настройки вида в этом запуске по умолчанию. */
        @Volatile var temporaryPort: Boolean = false
        @Volatile var password: String = ""
        @Volatile var previewPort: Int = 0
        @Volatile var previewToken: String = ""
    }
}
