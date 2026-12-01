package org.steamworkers.diag

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.Service
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.TimeZone

/**
 * Служба переднего плана: держит локальный сервер на Rust и каждые 10 секунд пишет отметку в файл.
 * По отметкам видно, как долго служба живёт в фоне (экран выключен, другое приложение поверх).
 */
class DiagService : Service() {
    @Volatile private var running = false

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            running = false
            stopForeground(STOP_FOREGROUND_REMOVE)
            stopSelf()
            return START_NOT_STICKY
        }
        val nm = getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(NotificationChannel(CHANNEL, "Диагностика", NotificationManager.IMPORTANCE_LOW))
        val n = Notification.Builder(this, CHANNEL)
            .setContentTitle("SW Diag работает")
            .setContentText("Локальный сервер на 127.0.0.1")
            .setSmallIcon(android.R.drawable.stat_notify_sync)
            .setOngoing(true)
            .build()
        if (Build.VERSION.SDK_INT >= 34) {
            startForeground(1, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE)
        } else {
            startForeground(1, n)
        }
        if (!running) {
            running = true
            val port = Native.startEcho()
            File(filesDir, "echo-port.txt").writeText(port.toString())
            Thread {
                val fmt = SimpleDateFormat("yyyy-MM-dd HH:mm:ss", Locale.US).apply { timeZone = TimeZone.getTimeZone("UTC") }
                val log = File(filesDir, "heartbeat.log")
                log.appendText("${fmt.format(Date())} служба запущена, порт $port\n")
                while (running) {
                    log.appendText("${fmt.format(Date())} жива\n")
                    try { Thread.sleep(10_000) } catch (_: InterruptedException) { break }
                }
                log.appendText("${fmt.format(Date())} служба остановлена\n")
            }.start()
        }
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        running = false
        super.onDestroy()
    }

    companion object {
        const val CHANNEL = "diag"
        const val ACTION_STOP = "org.steamworkers.diag.STOP"
    }
}
