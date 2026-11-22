package com.scft.mirroragent

import android.app.Activity
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.hardware.display.DisplayManager
import android.media.projection.MediaProjection
import android.media.projection.MediaProjectionManager
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.util.DisplayMetrics
import android.view.WindowManager
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat

/**
 * Foreground service (`mediaProjection`) owning the MediaProjection session and SCMR v1 server.
 */
class ScreenCaptureService : Service() {
    companion object {
        const val ACTION_START = "com.scft.mirroragent.action.START"
        const val ACTION_STOP = "com.scft.mirroragent.action.STOP"
        const val EXTRA_RESULT_CODE = "result_code"
        const val EXTRA_RESULT_DATA = "result_data"
        const val EXTRA_MAX_SIZE = "max_size"
        const val EXTRA_BITRATE = "bitrate"
        const val EXTRA_FPS = "fps"
        const val EXTRA_SOCKET_NAME = "socket_name"

        private const val CHANNEL_ID = "scft_mirror_capture"
        private const val NOTIF_ID = 1001

        @Volatile
        var isRunning: Boolean = false
            private set

        @Volatile
        var statusText: String = "Chưa chạy"
            private set
    }

    private var mediaProjection: MediaProjection? = null
    private var socketServer: SocketServer? = null
    private val mainHandler = Handler(Looper.getMainLooper())

    private val projectionCallback = object : MediaProjection.Callback() {
        override fun onStop() {
            stopCaptureAndService()
        }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            stopCaptureAndService()
            return START_NOT_STICKY
        }

        // Android 10-15 requires `startForeground(..., FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION)`
        // BEFORE `MediaProjectionManager.getMediaProjection()`.
        ensureNotificationChannel()
        val notification = buildNotification()
        ServiceCompat.startForeground(
            this,
            NOTIF_ID,
            notification,
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION
            } else {
                0
            }
        )

        val resultCode = intent?.getIntExtra(EXTRA_RESULT_CODE, Activity.RESULT_CANCELED)
            ?: Activity.RESULT_CANCELED
        val resultData: Intent? = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            intent?.getParcelableExtra(EXTRA_RESULT_DATA, Intent::class.java)
        } else {
            @Suppress("DEPRECATION")
            intent?.getParcelableExtra(EXTRA_RESULT_DATA)
        }

        if (resultCode != Activity.RESULT_OK || resultData == null) {
            statusText = "Thiếu quyền MediaProjection"
            stopCaptureAndService()
            return START_NOT_STICKY
        }

        stopActiveComponents()

        val mgr = getSystemService(Context.MEDIA_PROJECTION_SERVICE) as MediaProjectionManager
        val projection = mgr.getMediaProjection(resultCode, resultData)
        if (projection == null) {
            statusText = "Không khởi tạo được MediaProjection"
            stopCaptureAndService()
            return START_NOT_STICKY
        }

        projection.registerCallback(projectionCallback, mainHandler)
        mediaProjection = projection

        val (width, height, dpi) = currentDisplayMetrics()
        val maxSize = intent?.getIntExtra(EXTRA_MAX_SIZE, 1280) ?: 1280
        val bitrate = intent?.getIntExtra(EXTRA_BITRATE, 4_000_000) ?: 4_000_000
        val fps = intent?.getIntExtra(EXTRA_FPS, 30) ?: 30
        val socketName = intent?.getStringExtra(EXTRA_SOCKET_NAME)
            ?.takeIf { it.isNotBlank() }
            ?: MirrorProtocol.DEFAULT_SOCKET_NAME

        val server = SocketServer(
            socketName = socketName,
            mediaProjection = projection,
            displayWidth = width,
            displayHeight = height,
            densityDpi = dpi,
            defaultMaxSize = maxSize,
            defaultBitrate = bitrate,
            defaultFps = fps,
            onStatus = { status -> statusText = status }
        )
        socketServer = server
        isRunning = true
        server.start()
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        stopActiveComponents()
        super.onDestroy()
    }

    private fun stopCaptureAndService() {
        stopActiveComponents()
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    private fun stopActiveComponents() {
        isRunning = false
        statusText = "Đã dừng"
        runCatching { socketServer?.stop() }
        socketServer = null
        runCatching { mediaProjection?.unregisterCallback(projectionCallback) }
        runCatching { mediaProjection?.stop() }
        mediaProjection = null
    }

    private fun currentDisplayMetrics(): Triple<Int, Int, Int> {
        val wm = getSystemService(Context.WINDOW_SERVICE) as WindowManager
        val dm = getSystemService(Context.DISPLAY_SERVICE) as DisplayManager
        val dpi = resources.displayMetrics.densityDpi.coerceAtLeast(DisplayMetrics.DENSITY_MEDIUM)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            val bounds = wm.currentWindowMetrics.bounds
            return Triple(bounds.width(), bounds.height(), dpi)
        }
        val metrics = DisplayMetrics()
        @Suppress("DEPRECATION")
        dm.getDisplay(android.view.Display.DEFAULT_DISPLAY)?.getRealMetrics(metrics)
        return Triple(metrics.widthPixels.coerceAtLeast(720), metrics.heightPixels.coerceAtLeast(1280), dpi)
    }

    private fun ensureNotificationChannel() {
        val nm = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        val channel = NotificationChannel(
            CHANNEL_ID,
            getString(R.string.channel_name),
            NotificationManager.IMPORTANCE_LOW
        )
        nm.createNotificationChannel(channel)
    }

    private fun buildNotification(): Notification {
        return NotificationCompat.Builder(this, CHANNEL_ID)
            .setSmallIcon(android.R.drawable.presence_video_online)
            .setContentTitle(getString(R.string.notification_title))
            .setContentText(getString(R.string.notification_text))
            .setOngoing(true)
            .build()
    }
}
