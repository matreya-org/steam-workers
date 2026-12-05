package org.steamworkers.diag

import android.Manifest
import android.app.Activity
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Typeface
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.system.Os
import android.system.OsConstants
import android.view.View
import android.widget.Button
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import kotlin.concurrent.thread

/** Диагностика без внешних библиотек. Показывает результаты на экране; ключи и токены не выводит. */
class DiagActivity : Activity() {
    private lateinit var logView: TextView
    private lateinit var scroll: ScrollView
    private val fmt = SimpleDateFormat("HH:mm:ss", Locale.US)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // всё (кнопки и журнал) в одной прокручиваемой колонке
        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(24, 24, 24, 24)
        }
        scroll = ScrollView(this)
        logView = TextView(this).apply {
            typeface = Typeface.MONOSPACE
            textSize = 12f
            setTextIsSelectable(true)
        }
        fun section(title: String) {
            root.addView(label(title, 15f, Palette.light, bold = true).apply { setPadding(0, dp(16), 0, dp(6)) })
        }
        fun button(text: String, action: () -> Unit) {
            root.addView(Button(this).apply {
                this.text = text
                isAllCaps = false
                setOnClickListener { action() }
            })
        }
        button("Копировать журнал") { copyLog() }
        button("Поделиться журналом") { shareLog() }
        section("Проверки")
        button("Запустить всё (1-4)") { runAll() }
        button("1. HTTPS из Rust (встроенные сертификаты)") { thread { checkHttps() } }
        button("2. Локальный сервер: Rust к самому себе") { thread { checkRustLoopback() } }
        button("3. Локальный сервер: Kotlin по открытому HTTP") { thread { checkKotlinLoopback() } }
        button("4. Вставка из буфера обмена") { checkClipboard() }
        button("5. Открыть браузер (Intent)") { openBrowser() }
        button("6. Проверка перехвата паники") { log("паника: " + Native.testPanic()) }
        section("Фоновая служба")
        button("7. Служба: старт") { startDiagService() }
        button("8. Служба: что с ней сейчас") { thread { serviceStatus() } }
        button("9. Служба: стоп") { startService(Intent(this, DiagService::class.java).setAction(DiagService.ACTION_STOP)) }
        section("Программы на телефоне")
        button("10. Запуск бинарника (nativeLibraryDir и filesDir)") { thread { checkExec() } }
        button("11. Bun (официальный) из nativeLibraryDir") { thread { checkBun() } }
        section("Вход и движок")
        button("12. Войти через OpenRouter") { thread { signIn() } }
        button("13. Движок: старт (роутер + OpenCode)") { startEngine() }
        button("14. Движок: что сейчас") { log("движок: ${EngineService.status}, работает: ${EngineService.running}") }
        button("15. Окно OpenCode") { startActivity(Intent(this, WebActivity::class.java)) }
        button("16. Движок: стоп") { startService(Intent(this, EngineService::class.java).setAction(EngineService.ACTION_STOP)) }
        button("17. Сеть программы-роутера (net-test)") { thread { netTest() } }
        button("18. bun и bunx по короткому имени (оболочка)") { thread { checkBunLink() } }
        section("Журнал")
        root.addView(logView)
        scroll.addView(root)
        setContentView(scroll)
        scroll.padForSystemBars()
        header()
    }

    private fun log(msg: String) {
        val line = "${fmt.format(Date())} $msg\n"
        File(filesDir, "diag.log").appendText(line)
        runOnUiThread {
            logView.append(line)
        }
    }

    private fun header() {
        Native.installPanicHook(File(filesDir, "panic.log").absolutePath)
        val page = try { Os.sysconf(OsConstants._SC_PAGESIZE) } catch (e: Throwable) { -1 }
        log("устройство: ${Build.MANUFACTURER} ${Build.MODEL} · Android ${Build.VERSION.RELEASE} (API ${Build.VERSION.SDK_INT})")
        log("ABI: ${Build.SUPPORTED_ABIS.joinToString()} · размер страницы памяти: $page")
        log("Rust: ${Native.info()}")
        val panic = File(filesDir, "panic.log")
        if (panic.exists() && panic.length() > 0) log("ПАНИКА С ПРОШЛОГО ЗАПУСКА:\n" + panic.readText().take(1500))
    }

    private fun runAll() {
        thread {
            checkHttps()
            checkRustLoopback()
            checkKotlinLoopback()
            runOnUiThread { checkClipboard() }
        }
    }

    private fun checkHttps() {
        log("1. HTTPS /models (без ключа)…")
        log("   " + Native.httpsGet("https://openrouter.ai/api/v1/models"))
    }

    private fun checkRustLoopback() {
        val port = Native.startEcho()
        if (port <= 0) { log("2. НЕТ: сервер не запустился"); return }
        log("2. Rust к самому себе, порт $port: " + Native.selfConnect(port))
    }

    private fun checkKotlinLoopback() {
        val port = Native.startEcho()
        if (port <= 0) { log("3. НЕТ: сервер не запустился"); return }
        try {
            val c = URL("http://127.0.0.1:$port/").openConnection() as HttpURLConnection
            c.connectTimeout = 3000
            c.readTimeout = 3000
            val body = c.inputStream.bufferedReader().readText()
            log("3. Kotlin по HTTP на 127.0.0.1: код ${c.responseCode}, ответ «$body»")
        } catch (e: Throwable) {
            log("3. НЕТ: ${e.javaClass.simpleName}: ${e.message}")
        }
    }

    private fun runExec(label: String, vararg cmd: String) {
        try {
            val p = ProcessBuilder(*cmd).redirectErrorStream(true).start()
            val out = p.inputStream.bufferedReader().readText().trim()
            val code = p.waitFor()
            log("   $label: код $code, вывод: ${out.take(200)}")
        } catch (e: Throwable) {
            log("   $label: НЕТ ${e.javaClass.simpleName}: ${e.message?.take(160)}")
        }
    }

    private fun checkExec() {
        val dir = applicationInfo.nativeLibraryDir
        log("10. targetSdk ${applicationInfo.targetSdkVersion}; nativeLibraryDir = $dir")
        runExec("из nativeLibraryDir (libexecprobe.so)", "$dir/libexecprobe.so", "a", "b")
        try {
            val copy = File(filesDir, "execprobe-copy")
            File(dir, "libexecprobe.so").copyTo(copy, overwrite = true)
            copy.setExecutable(true)
            runExec("из filesDir (ожидается запрет W^X)", copy.path, "a", "b")
        } catch (e: Throwable) {
            log("   копия в filesDir: НЕТ ${e.javaClass.simpleName}: ${e.message?.take(120)}")
        }
        runExec("системный /system/bin/sh", "/system/bin/sh", "-c", "echo shell-ok; id -u")
    }

    private fun runBun(label: String, vararg args: String) {
        val bun = "${applicationInfo.nativeLibraryDir}/libbun.so"
        try {
            val pb = ProcessBuilder(bun, *args).redirectErrorStream(true)
            pb.environment()["HOME"] = filesDir.path
            pb.environment()["TMPDIR"] = cacheDir.path
            pb.directory(filesDir)
            val p = pb.start()
            val out = p.inputStream.bufferedReader().readText().trim()
            val code = p.waitFor()
            log("   $label: код $code, вывод: ${out.take(300)}")
        } catch (e: Throwable) {
            log("   $label: НЕТ ${e.javaClass.simpleName}: ${e.message?.take(160)}")
        }
    }

    private fun checkBun() {
        log("11. Официальный Bun из nativeLibraryDir")
        runBun("bun --version", "--version")
        runBun("JavaScript (JIT)", "-e", "console.log(JSON.stringify({sum: [1,2,3].reduce((a,b)=>a+b,0), arch: process.arch, platform: process.platform}))")
        runBun("файлы (statx)", "-e", "const fs=require('fs');fs.writeFileSync(process.env.HOME+'/bun-probe.txt','ok');console.log(fs.statSync(process.env.HOME+'/bun-probe.txt').size)")
        runBun("сеть (HTTPS)", "-e", "fetch('https://openrouter.ai/api/v1/models').then(r=>console.log('HTTP',r.status)).catch(e=>console.log('ERR',String(e)))")
        runBun("локальный сервер", "-e", "const s=Bun.serve({port:0,fetch(){return new Response('ok')}});fetch('http://127.0.0.1:'+s.port).then(r=>r.text()).then(t=>{console.log('serve',t);s.stop()})")
    }

    private fun checkBunLink() {
        log("18. bun и bunx по короткому имени, как их видит оболочка нейросети")
        try {
            val pb = ProcessBuilder("/system/bin/sh", "-c", "bun --version; bunx --version")
            pb.environment()["PATH"] = Engine.binDir(this).path + ":" + (System.getenv("PATH") ?: "/system/bin")
            pb.environment()["HOME"] = Engine.ocHome(this).path
            pb.environment()["TMPDIR"] = cacheDir.path
            pb.redirectErrorStream(true)
            val p = pb.start()
            p.inputStream.bufferedReader().forEachLine { log("   $it") }
            log("   код ${p.waitFor()}")
        } catch (e: Throwable) {
            log("18. НЕТ: ${e.javaClass.simpleName}: ${e.message?.take(160)}")
        }
    }

    private fun netTest() {
        log("17. Проверка сети программой-роутером (как её запускает приложение)")
        try {
            val pb = ProcessBuilder("${applicationInfo.nativeLibraryDir}/${Engine.ROUTER}", "net-test").redirectErrorStream(true)
            pb.environment().putAll(Engine.routerEnv(this))
            val p = pb.start()
            p.inputStream.bufferedReader().forEachLine { log("   $it") }
            log("   код ${p.waitFor()}")
        } catch (e: Throwable) {
            log("17. НЕТ: ${e.javaClass.simpleName}: ${e.message?.take(160)}")
        }
    }

    private fun signIn() {
        log("12. Вход через OpenRouter: запускаю программу входа")
        // пока открыт браузер, приложение в фоне: служба переднего плана сохраняет доступ в сеть
        try { startForegroundService(Intent(this, DiagService::class.java)) } catch (_: Throwable) {}
        val ok = Engine.signIn(this,
            onUrl = { url ->
                log("   ссылка входа получена, открываю браузер (нажмите Authorize)")
                runOnUiThread { try { startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url))) } catch (e: Throwable) { log("   НЕТ: ${e.javaClass.simpleName}") } }
            },
            onLine = { l -> log("   ${l.take(160)}") })
        log(if (ok) "   вход завершён" else "   вход не удался")
        startService(Intent(this, DiagService::class.java).setAction(DiagService.ACTION_STOP))
    }

    private fun startEngine() {
        if (Build.VERSION.SDK_INT >= 33 && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 2)
            log("13. Нужно разрешение на уведомления: подтвердите и нажмите ещё раз")
            return
        }
        startForegroundService(Intent(this, EngineService::class.java))
        log("13. Движок запускается (распаковка, роутер, OpenCode); проверьте кнопкой 14")
    }

    private fun checkClipboard() {
        val cm = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        val t = cm.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(this)?.toString()
        if (t.isNullOrEmpty()) {
            log("4. Буфер пуст или недоступен. Скопируйте любой текст и нажмите ещё раз.")
        } else {
            // содержимое не показываем: только длина и признак ключа
            log("4. Буфер обмена: ${t.length} знаков, начинается с «sk-»: ${t.startsWith("sk-")}")
        }
    }

    private fun openBrowser() {
        try {
            startActivity(Intent(Intent.ACTION_VIEW, Uri.parse("https://openrouter.ai/")))
            log("5. Intent на браузер отправлен")
        } catch (e: Throwable) {
            log("5. НЕТ: ${e.javaClass.simpleName}: ${e.message}")
        }
    }

    private fun startDiagService() {
        if (Build.VERSION.SDK_INT >= 33 && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            log("7. Нужно разрешение на уведомления: подтвердите окно и нажмите «Служба: старт» ещё раз")
            requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 1)
            return
        }
        try {
            startForegroundService(Intent(this, DiagService::class.java))
            log("7. Служба запущена. Уйдите на главный экран, выключите экран, подождите 5-10 минут, потом вернитесь и нажмите 8.")
        } catch (e: Throwable) {
            log("7. НЕТ: ${e.javaClass.simpleName}: ${e.message}")
        }
    }

    private fun serviceStatus() {
        val hb = File(filesDir, "heartbeat.log")
        if (!hb.exists()) { log("8. Отметок нет: служба ещё не запускалась"); return }
        val lines = hb.readLines()
        log("8. Отметок: ${lines.size}. Первая: ${lines.first()}")
        log("   Последняя: ${lines.last()}")
        val port = File(filesDir, "echo-port.txt").takeIf { it.exists() }?.readText()?.trim()?.toIntOrNull()
        if (port != null) log("   Служба отвечает на порту $port: " + Native.selfConnect(port))
    }

    /** Весь сохранённый журнал (а не только то, что на экране после поворота) и состояние движка. */
    private fun savedLog(): String {
        val saved = File(filesDir, "diag.log").takeIf { it.exists() }?.readText()?.takeLast(60_000) ?: ""
        val engine = File(filesDir, "engine.log").takeIf { it.exists() }?.readText()?.takeLast(8_000) ?: ""
        return "$saved\n--- движок: ${EngineService.status}\n$engine"
    }

    private fun copyLog() {
        val cm = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        cm.setPrimaryClip(ClipData.newPlainText("журнал", savedLog()))
        log("журнал скопирован в буфер обмена")
    }

    private fun shareLog() {
        val i = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, savedLog())
        startActivity(Intent.createChooser(i, "Поделиться журналом"))
    }
}
