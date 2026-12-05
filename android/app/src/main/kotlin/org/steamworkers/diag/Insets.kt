package org.steamworkers.diag

import android.os.Build
import android.view.View
import android.view.WindowInsets

/**
 * Отступы под системные панели, вырез и, если нужно, клавиатуру.
 * `WindowInsets.getInsets` и `WindowInsets.Type` есть только с Android 11 (API 30), а приложение ставится и на Android 8–10.
 */
fun View.padForSystemBars(keyboard: Boolean = false) {
    setOnApplyWindowInsetsListener { v, insets ->
        if (Build.VERSION.SDK_INT >= 30) {
            var types = WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout()
            if (keyboard) types = types or WindowInsets.Type.ime()
            val b = insets.getInsets(types)
            v.setPadding(b.left, b.top, b.right, b.bottom)
        } else {
            // до Android 11 клавиатура уже входит в системные отступы при adjustResize
            @Suppress("DEPRECATION")
            v.setPadding(insets.systemWindowInsetLeft, insets.systemWindowInsetTop, insets.systemWindowInsetRight, insets.systemWindowInsetBottom)
        }
        insets
    }
}
