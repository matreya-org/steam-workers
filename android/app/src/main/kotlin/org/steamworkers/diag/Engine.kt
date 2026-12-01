package org.steamworkers.diag

import android.content.Context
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
        marker.writeText(stamp)
    }

    /** Настройки OpenCode: один провайдер, наш роутер, модель free-auto (как в десктопной программе). */
    fun openCodeConfig(port: Int, token: String): String = JSONObject()
        .put("\$schema", "https://opencode.ai/config.json")
        .put("model", "steamworkers/free-auto")
        .put("small_model", "steamworkers/free-auto")
        .put("enabled_providers", org.json.JSONArray().put("steamworkers"))
        .put("providers", JSONObject().put("steamworkers", JSONObject()
            .put("name", "Steam Workers")
            .put("package", "@ai-sdk/openai-compatible")
            .put("settings", JSONObject().put("baseURL", "http://127.0.0.1:$port/v1").put("apiKey", token))
            .put("models", JSONObject().put("free-auto", JSONObject().put("name", "Free (auto)")))))
        .toString()

    fun httpOk(url: String): Boolean = try {
        val c = URL(url).openConnection() as HttpURLConnection
        c.connectTimeout = 1500
        c.readTimeout = 3000
        c.responseCode in 200..399
    } catch (_: Throwable) { false }
}
