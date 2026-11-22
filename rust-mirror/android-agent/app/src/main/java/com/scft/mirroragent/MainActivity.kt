package com.scft.mirroragent

import android.Manifest
import android.app.Activity
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.media.projection.MediaProjectionManager
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.view.Gravity
import android.widget.Button
import android.widget.LinearLayout
import android.widget.TextView
import androidx.activity.result.contract.ActivityResultContracts
import androidx.appcompat.app.AppCompatActivity
import androidx.core.content.ContextCompat

/**
 * Prompts the user explicitly for MediaProjection screen-capture consent and starts
 * `ScreenCaptureService` with the one-shot consent token.
 */
class MainActivity : AppCompatActivity() {
    private lateinit var statusLabel: TextView
    private lateinit var toggleButton: Button
    private val uiHandler = Handler(Looper.getMainLooper())

    private var maxSize: Int = 1280
    private var bitrate: Int = 4_000_000
    private var fps: Int = 30
    private var socketName: String = MirrorProtocol.DEFAULT_SOCKET_NAME

    private val notificationPermissionLauncher = registerForActivityResult(
        ActivityResultContracts.RequestPermission()
    ) { _ ->
        requestMediaProjectionConsent()
    }

    private val mediaProjectionLauncher = registerForActivityResult(
        ActivityResultContracts.StartActivityForResult()
    ) { result ->
        if (result.resultCode == Activity.RESULT_OK && result.data != null) {
            val svcIntent = Intent(this, ScreenCaptureService::class.java).apply {
                action = ScreenCaptureService.ACTION_START
                putExtra(ScreenCaptureService.EXTRA_RESULT_CODE, result.resultCode)
                putExtra(ScreenCaptureService.EXTRA_RESULT_DATA, result.data)
                putExtra(ScreenCaptureService.EXTRA_MAX_SIZE, maxSize)
                putExtra(ScreenCaptureService.EXTRA_BITRATE, bitrate)
                putExtra(ScreenCaptureService.EXTRA_FPS, fps)
                putExtra(ScreenCaptureService.EXTRA_SOCKET_NAME, socketName)
            }
            ContextCompat.startForegroundService(this, svcIntent)
            refreshUi()
        } else {
            statusLabel.text = "Người dùng đã từ chối quyền chia sẻ màn hình."
        }
    }

    private val ticker = object : Runnable {
        override fun run() {
            refreshUi()
            uiHandler.postDelayed(this, 500)
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        readConfigFromIntent(intent)

        statusLabel = TextView(this).apply {
            textSize = 16f
            gravity = Gravity.CENTER
            setPadding(24, 24, 24, 24)
        }
        toggleButton = Button(this).apply {
            setOnClickListener {
                if (ScreenCaptureService.isRunning) {
                    stopCaptureService()
                } else {
                    startCaptureFlow()
                }
            }
        }

        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER
            setPadding(48, 48, 48, 48)
            addView(statusLabel)
            addView(toggleButton)
        }
        setContentView(root)
        refreshUi()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        readConfigFromIntent(intent)
    }

    override fun onResume() {
        super.onResume()
        uiHandler.post(ticker)
    }

    override fun onPause() {
        uiHandler.removeCallbacks(ticker)
        super.onPause()
    }

    private fun readConfigFromIntent(intent: Intent?) {
        if (intent == null) return
        maxSize = intent.getIntExtra("max_size", maxSize)
        bitrate = intent.getIntExtra("bitrate", bitrate)
        fps = intent.getIntExtra("fps", fps)
        intent.getStringExtra("socket_name")?.takeIf { it.isNotBlank() }?.let { socketName = it }
    }

    private fun startCaptureFlow() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            val granted = ContextCompat.checkSelfPermission(
                this,
                Manifest.permission.POST_NOTIFICATIONS
            ) == PackageManager.PERMISSION_GRANTED
            if (!granted) {
                notificationPermissionLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
                return
            }
        }
        requestMediaProjectionConsent()
    }

    private fun requestMediaProjectionConsent() {
        val mgr = getSystemService(Context.MEDIA_PROJECTION_SERVICE) as MediaProjectionManager
        mediaProjectionLauncher.launch(mgr.createScreenCaptureIntent())
    }

    private fun stopCaptureService() {
        val stopIntent = Intent(this, ScreenCaptureService::class.java).apply {
            action = ScreenCaptureService.ACTION_STOP
        }
        startService(stopIntent)
        refreshUi()
    }

    private fun refreshUi() {
        val running = ScreenCaptureService.isRunning
        statusLabel.text = if (running) {
            "Trạng thái: ${ScreenCaptureService.statusText}\nSocket: localabstract:$socketName"
        } else {
            "SCFT Mirror Agent sẵn sàng.\nBấm nút bên dưới để cấp quyền MediaProjection."
        }
        toggleButton.text = if (running) "Dừng chia sẻ màn hình" else "Bắt đầu chia sẻ màn hình"
    }
}
