package org.steamworkers.diag

/** Мост к библиотеке на Rust (libsteamworkers_diag.so). */
object Native {
    init {
        System.loadLibrary("steamworkers_diag")
    }

    @JvmStatic external fun info(): String
    @JvmStatic external fun installPanicHook(path: String)
    @JvmStatic external fun httpsGet(url: String): String
    @JvmStatic external fun startEcho(): Int
    @JvmStatic external fun selfConnect(port: Int): String
    @JvmStatic external fun testPanic(): String
}
