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
import java.net.ServerSocket
import java.security.SecureRandom
import kotlin.concurrent.thread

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
            shutdown()
            stopForeground(STOP_FOREGROUND_REMOVE)
            stopSelf()
            return START_NOT_STICKY
        }
        val nm = getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(NotificationChannel(CHANNEL, "Движок", NotificationManager.IMPORTANCE_LOW))
        val n = Notification.Builder(this, CHANNEL)
            .setContentTitle("Steam Workers работает")
            .setContentText("OpenCode и роутер бесплатных моделей")
            .setSmallIcon(android.R.drawable.stat_notify_sync)
            .setOngoing(true)
            .build()
        if (Build.VERSION.SDK_INT >= 34) startForeground(2, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE) else startForeground(2, n)
        if (oc == null && router == null) thread { startEngine() }
        return START_NOT_STICKY
    }

    private fun log(msg: String) {
        status = msg
        File(filesDir, "engine.log").appendText("${System.currentTimeMillis() / 1000} $msg\n")
    }

    private fun freePort(): Int = ServerSocket(0).use { it.localPort }

    private fun startEngine() {
        try {
            running = false
            log("распаковка пакета OpenCode")
            Engine.ensureAssets(this)
            val native = applicationInfo.nativeLibraryDir

            log("запуск роутера")
            val rpb = ProcessBuilder("$native/${Engine.ROUTER}", "router")
            rpb.environment().putAll(Engine.routerEnv(this))
            rpb.redirectError(File(filesDir, "router.err"))
            val rp = rpb.start()
            router = rp
            val line = rp.inputStream.bufferedReader().readLine()
            if (line == null) {
                val err = File(filesDir, "router.err").takeIf { it.exists() }?.readText()?.takeLast(300) ?: ""
                log("роутер не запустился (нужен вход через OpenRouter): $err")
                shutdown(); return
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
            preview = ppb.start()

            password = ByteArray(24).also { SecureRandom().nextBytes(it) }.joinToString("") { "%02x".format(it) }
            ocPort = freePort()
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
            env["OPENCODE_CONFIG_CONTENT"] = Engine.openCodeConfig(rport, rtoken, Engine.allowlistDir(this).path)
            env["SW_PORT"] = ocPort.toString()
            // чтобы команда sw в оболочке нейросети нашла подключения GitHub и GitLab
            env["STEAMWORKERS_HOME"] = Engine.swHome(this).path
            env["STEAMWORKERS_KEYSTORE"] = "file"
            opb.redirectErrorStream(true)
            opb.redirectOutput(File(filesDir, "opencode.log"))
            oc = opb.start()

            val deadline = System.currentTimeMillis() + 90_000
            while (System.currentTimeMillis() < deadline) {
                if (!oc!!.isAlive) { log("OpenCode завершился (код ${oc!!.exitValue()}), см. opencode.log"); shutdown(); return }
                if (Engine.httpOk("http://127.0.0.1:$ocPort/")) { running = true; log("готово: OpenCode на порту $ocPort, роутер на порту $rport"); return }
                Thread.sleep(500)
            }
            log("OpenCode не ответил за 90 секунд")
        } catch (e: Throwable) {
            log("ошибка запуска: ${e.javaClass.simpleName}: ${e.message}")
            shutdown()
        }
    }

    private fun shutdown() {
        running = false
        oc?.destroy(); router?.destroy(); preview?.destroy()
        oc = null; router = null; preview = null
        previewPort = 0
        if (status.startsWith("готово")) status = "остановлен"
    }

    override fun onDestroy() {
        shutdown()
        super.onDestroy()
    }

    companion object {
        const val CHANNEL = "engine"
        const val ACTION_STOP = "org.steamworkers.diag.ENGINE_STOP"
        @Volatile var status: String = "остановлен"
        @Volatile var running: Boolean = false
        @Volatile var ocPort: Int = 0
        @Volatile var password: String = ""
        @Volatile var previewPort: Int = 0
        @Volatile var previewToken: String = ""
    }
}
