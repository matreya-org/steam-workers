package org.steamworkers.diag

import android.content.Context
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.net.HttpURLConnection
import java.net.URL

/** Общие вещи движка: папки, окружение процессов, распаковка пакета OpenCode из assets. */
object Engine {
    const val ROUTER = "libswrouter.so"
    const val BUN = "libbun.so"

    fun swHome(c: Context) = File(c.filesDir, "swhome").apply { mkdirs() }
    fun ocDir(c: Context) = File(c.filesDir, "oc")
    /** Плагин-фильтр моделей OpenCode (тот же файл, что и в десктопной программе). */
    fun allowlistDir(c: Context) = File(ocDir(c), "free-allowlist")
    fun ocHome(c: Context) = File(c.filesDir, "ochome").apply { mkdirs() }
    fun workspace(c: Context) = File(c.filesDir, "workspace").apply { mkdirs() }

    fun routerEnv(c: Context): Map<String, String> = mapOf(
        "STEAMWORKERS_HOME" to swHome(c).path,
        "STEAMWORKERS_KEYSTORE" to "file",
        "HOME" to ocHome(c).path,
        "TMPDIR" to c.cacheDir.path,
    )

    /** Копирует пакет OpenCode из assets в файлы приложения, если приложение обновилось. */
    fun ensureAssets(c: Context) {
        val dir = ocDir(c)
        val marker = File(dir, ".installed")
        val stamp = c.packageManager.getPackageInfo(c.packageName, 0).lastUpdateTime.toString()
        if (marker.exists() && marker.readText() == stamp) return
        dir.deleteRecursively()
        dir.mkdirs()
        for (name in c.assets.list("oc") ?: emptyArray()) {
            c.assets.open("oc/$name").use { input -> File(dir, name).outputStream().use { input.copyTo(it) } }
        }
        c.assets.open("preview-server.js").use { input -> File(dir, "preview-server.js").outputStream().use { input.copyTo(it) } }
        val allow = allowlistDir(c).apply { mkdirs() }
        c.assets.open("free-allowlist.js").use { input -> File(allow, "index.js").outputStream().use { input.copyTo(it) } }
        marker.writeText(stamp)
    }

    /** Папка с короткими именами программ: `bun` и `bunx` для оболочки нейросети (ссылки на libbun.so, заново при каждом запуске). */
    fun binDir(c: Context): File {
        val dir = File(c.filesDir, "bin").apply { mkdirs() }
        val target = "${c.applicationInfo.nativeLibraryDir}/$BUN"
        // sw — наша программа: через неё нейросеть отправляет проекты в GitHub и GitLab
        val sw = "${c.applicationInfo.nativeLibraryDir}/$ROUTER"
        for ((name, to) in listOf("bun" to target, "bunx" to target, "sw" to sw)) {
            val link = File(dir, name)
            try { link.delete(); android.system.Os.symlink(to, link.path) } catch (_: Throwable) {}
        }
        return dir
    }

    /**
     * Подсказка для нейросети: что за среда, как показать сайт пользователю. Лежит в общих настройках OpenCode, а не
     * в рабочей папке: из папки отдельного проекта OpenCode выше своей папки не ищет. Файл наш, пишется заново;
     * свои пожелания пользователь кладёт в AGENTS.md проекта.
     */
    fun ensureAgentNotes(c: Context) {
        val dir = File(ocHome(c), ".config/opencode").apply { mkdirs() }
        val where = "\nThe workspace is `${workspace(c).path}`. Projects are folders inside it.\n"
        File(dir, "AGENTS.md").writeText(AGENT_NOTES + where + GIT_NOTES)
    }

    /** Папку проекта создаёт программа роутера (там же проверка имени). Возвращает путь либо причину отказа. */
    fun newProject(c: Context, name: String): Pair<String?, String?> = try {
        val pb = ProcessBuilder("${c.applicationInfo.nativeLibraryDir}/$ROUTER", "new-project", workspace(c).path, "--", name)
        pb.environment().putAll(routerEnv(c))
        val p = pb.start()
        val out = p.inputStream.bufferedReader().readText().trim()
        val err = p.errorStream.bufferedReader().readText().trim()
        if (p.waitFor() == 0 && out.isNotEmpty()) out to null else null to err.ifBlank { "Не удалось создать папку." }
    } catch (e: Throwable) {
        null to "${e.javaClass.simpleName}: ${e.message}"
    }

    private const val GIT_NOTES = """
## GitHub and GitLab
There is no git here. To put a project on GitHub or GitLab run `sw publish <folder>`.
Options: `--to github|gitlab`, `--name repo` or `--name owner/repo`, `--message "text"`, `--public`, `--existing`.
A new repository is private. Use `--public` or `--existing` (write into a repository this folder was never sent to) only after the user agreed. Files are added and updated, never deleted.
`sw connections` shows who is signed in. If nobody is, ask the user to press «Подключить GitHub» (or GitLab) on the app's main screen. Never ask the user for passwords or tokens.
"""

    private const val AGENT_NOTES = """# Where you are running

You run inside the Cosmo Coder app on an Android phone, with the free-model router. There is no desktop.
Tools: the shell has `bun` and `bunx` (a JavaScript runtime and package manager). There is no node, git, python or compiler.

## Websites (best use of this app)
- Keep a site inside the current project folder, for example `index.html` there (or a subfolder). Plain HTML, CSS and JavaScript work best; `bun install` works for packages.
- The user taps «Меню» → «Предпросмотр сайта» and sees the whole workspace in a browser window. Tell them the path from the workspace, for example `/myproject/`.
- Need a server (an API, hot reload)? Start it with `bun` on a port above 3000 bound to 127.0.0.1, run it in the background, and tell the user to type the port number in the address bar of the preview.

## Android apps
- You can write complete Gradle and Kotlin sources, but they cannot be built on the phone (no Android SDK). Say this plainly and explain that the build runs in an online CI service.

Keep answers short and use the language of the user.
"""

    /**
     * Настройки OpenCode: основная модель free-auto через наш роутер (как в десктопной программе). Дополнительно открыты
     * бесплатные модели самого OpenCode без обучения на запросах; подключать аккаунты запрещено, платные модели выключены.
     */
    fun openCodeConfig(port: Int, token: String, allowlist: String): String = JSONObject()
        .put("\$schema", "https://opencode.ai/config.json")
        .put("model", "steamworkers/free-auto")
        .put("small_model", "steamworkers/free-auto")
        .put("enabled_providers", JSONArray().put("steamworkers").put("opencode"))
        .put("providers", JSONObject().put("steamworkers", JSONObject()
            .put("name", "Cosmo Coder")
            .put("package", "@ai-sdk/openai-compatible")
            .put("settings", JSONObject().put("baseURL", "http://127.0.0.1:$port/v1").put("apiKey", token))
            .put("models", JSONObject().put("free-auto", JSONObject().put("name", "Free (auto)")))))
        .put("policies", JSONArray()
            .put(JSONObject().put("action", "integration.connect").put("resource", "*").put("effect", "deny"))
            .put(JSONObject().put("action", "integration.use").put("resource", "opencode#*").put("effect", "deny")))
        .put("plugins", JSONArray().put(allowlist))
        .toString()

    /** Есть пригодный ключ. Ключ без лимита, сохранённый прежней версией, пригодным не считается: нужен новый вход. */
    fun hasKey(c: Context): Boolean = File(swHome(c), "key").let { it.exists() && it.length() > 20 } && !lastSignIn(c).startsWith("NOLIMIT")

    /** Строка последнего удачного входа ("OK limit=0.5 usage=0"), хранится рядом с ключом. */
    fun lastSignIn(c: Context): String = File(swHome(c), "signin.txt").takeIf { it.exists() }?.readText()?.trim() ?: ""

    @Volatile private var signingIn: Process? = null

    fun cancelSignIn() {
        signingIn?.destroy()
    }

    /**
     * Вход через OpenRouter: запускает `libswrouter.so sign-in`, отдаёт адрес входа в onUrl и строки состояния в onLine.
     * Возвращает true, если ключ сохранён (без лимита трат он не сохраняется: приходит строка NOLIMIT).
     * Блокирует поток до конца входа (до 10 минут).
     */
    fun signIn(c: Context, onUrl: (String) -> Unit, onLine: (String) -> Unit): Boolean {
        return try {
            val pb = ProcessBuilder("${c.applicationInfo.nativeLibraryDir}/$ROUTER", "sign-in").redirectErrorStream(true)
            pb.environment().putAll(routerEnv(c))
            val p = pb.start()
            signingIn = p
            var ok = false
            p.inputStream.bufferedReader().forEachLine { l ->
                when {
                    l.startsWith("AUTH_URL ") -> onUrl(l.removePrefix("AUTH_URL ").trim())
                    l.startsWith("OK ") -> {
                        ok = true
                        File(swHome(c), "signin.txt").writeText(l)
                        onLine(l)
                    }
                    else -> onLine(l)
                }
            }
            p.waitFor() == 0 && ok
        } catch (e: Throwable) {
            onLine("${e.javaClass.simpleName}: ${e.message}")
            false
        }
    }

    /** Вход настроен в этой сборке (ready) и под каким именем выполнен (login). */
    data class Git(val ready: Boolean, val login: String?)

    private fun routerRun(c: Context, vararg args: String): Process {
        val pb = ProcessBuilder(listOf("${c.applicationInfo.nativeLibraryDir}/$ROUTER") + args).redirectErrorStream(true)
        pb.environment().putAll(routerEnv(c))
        return pb.start()
    }

    /** Строки вида `github ready=yes login=имя` от `libswrouter.so connections`. */
    fun gitStates(c: Context): Map<String, Git> = try {
        val p = routerRun(c, "connections")
        val lines = p.inputStream.bufferedReader().readLines()
        p.waitFor()
        lines.mapNotNull { line ->
            val parts = line.split(" ")
            if (parts.size < 3) null
            else parts[0] to Git(parts[1] == "ready=yes", parts[2].removePrefix("login=").takeIf { it != "-" })
        }.toMap()
    } catch (_: Throwable) { emptyMap() }

    fun disconnectGit(c: Context, host: String) {
        try { routerRun(c, "disconnect", host).waitFor() } catch (_: Throwable) {}
    }

    @Volatile private var connecting: Process? = null
    @Volatile private var cancelled = false

    fun cancelGit() {
        cancelled = true
        connecting?.destroy()
    }

    /** Вход по коду. Возвращает null при успехе, иначе текст отказа. Блокирует поток до конца входа. */
    fun connectGit(c: Context, host: String, onCode: (String) -> Unit, onUrl: (String) -> Unit): String? {
        return try {
            cancelled = false
            val p = routerRun(c, "connect", host)
            connecting = p
            var last = ""
            var ok = false
            p.inputStream.bufferedReader().forEachLine { l ->
                when {
                    l.startsWith("CODE ") -> onCode(l.removePrefix("CODE ").trim())
                    l.startsWith("OPEN ") -> onUrl(l.removePrefix("OPEN ").trim())
                    l.startsWith("OK ") -> ok = true
                    l.isNotBlank() -> last = l
                }
            }
            if (p.waitFor() == 0 && ok) null else if (cancelled) "Вход отменён" else last.ifBlank { "Вход не удался" }
        } catch (e: Throwable) {
            if (cancelled) "Вход отменён" else "${e.javaClass.simpleName}: ${e.message}"
        } finally {
            connecting = null
        }
    }

    fun httpOk(url: String): Boolean = try {
        val c = URL(url).openConnection() as HttpURLConnection
        c.connectTimeout = 1500
        c.readTimeout = 3000
        c.responseCode in 200..399
    } catch (_: Throwable) { false }
}
