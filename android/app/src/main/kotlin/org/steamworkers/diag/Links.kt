package org.steamworkers.diag

import android.content.Context
import android.webkit.WebResourceRequest

/** Другим приложениям из окна с веб-страницей отдаём только обычные ссылки и только по нажатию человека. */
fun openOutside(c: Context, request: WebResourceRequest) {
    if (request.hasGesture() && request.url.scheme in listOf("http", "https", "mailto")) Flows.openBrowser(c, request.url.toString())
}

/**
 * Адрес на этом же телефоне, но не сам OpenCode. Cookie браузер не различает по портам, поэтому такой запрос
 * из окна OpenCode отдал бы вход любой программе, которая слушает соседний порт.
 */
fun otherLocalServer(host: String?, port: Int, ocPort: Int): Boolean {
    val h = host?.lowercase()?.trim('[', ']') ?: return false
    val local = h == "localhost" || h.endsWith(".localhost") || h.startsWith("127.") || h == "0.0.0.0" ||
        h == "::1" || h == "::" || h.startsWith("::ffff:")
    return local && !(h == "127.0.0.1" && port == ocPort)
}
