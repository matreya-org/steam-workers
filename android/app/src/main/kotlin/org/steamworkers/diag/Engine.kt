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
        for (name in listOf("bun", "bunx")) {
            val link = File(dir, name)
            try { link.delete(); android.system.Os.symlink(target, link.path) } catch (_: Throwable) {}
        }
        return dir
    }

    /** Подсказка для нейросети: что за среда, как показать сайт пользователю. Не перезаписываем, если файл уже есть (пользователь мог его править). */
    fun ensureAgentNotes(c: Context) {
        val f = File(workspace(c), "AGENTS.md")
        if (f.exists()) return
        f.writeText(AGENT_NOTES)
    }

    private const val AGENT_NOTES = """# Where you are running

You run inside the Steam Workers app on an Android phone, with the free-model router. There is no desktop.
Tools: the shell has `bun` and `bunx` (a JavaScript runtime and package manager). There is no node, git, python or compiler.

## Websites (best use of this app)
- Put each site in its own subfolder of this directory, for example `mysite/index.html`. Plain HTML, CSS and JavaScript work best; `bun install` works for packages.
- The user taps «Предпросмотр» (Preview) in the app and sees this directory in a browser window. Tell them the folder to open, for example `/mysite/`.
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
            .put("name", "Steam Workers")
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

    fun httpOk(url: String): Boolean = try {
        val c = URL(url).openConnection() as HttpURLConnection
        c.connectTimeout = 1500
        c.readTimeout = 3000
        c.responseCode in 200..399
    } catch (_: Throwable) { false }
}
