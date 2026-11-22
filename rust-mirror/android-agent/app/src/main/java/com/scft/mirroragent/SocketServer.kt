package com.scft.mirroragent

import android.media.projection.MediaProjection
import android.net.LocalServerSocket
import android.net.LocalSocket
import android.os.Build
import java.io.BufferedInputStream
import java.io.BufferedOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.EOFException
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.math.max
import kotlin.math.roundToInt

/**
 * Listens on `localabstract:<socketName>` forwarded over ADB, serving one active SCMR v1 client.
 */
class SocketServer(
    private val socketName: String,
    private val mediaProjection: MediaProjection,
    private val displayWidth: Int,
    private val displayHeight: Int,
    private val densityDpi: Int,
    private val defaultMaxSize: Int,
    private val defaultBitrate: Int,
    private val defaultFps: Int,
    private val onStatus: (String) -> Unit
) {
    private val running = AtomicBoolean(false)
    private val clientBusy = AtomicBoolean(false)
    private var serverSocket: LocalServerSocket? = null
    private var acceptThread: Thread? = null

    @Volatile
    private var activeEncoder: ScreenEncoder? = null

    @Volatile
    private var activeClientSocket: LocalSocket? = null

    fun start() {
        if (!running.compareAndSet(false, true)) return
        val ss = LocalServerSocket(socketName)
        serverSocket = ss
        acceptThread = Thread({ acceptLoop(ss) }, "scft-scmr-accept").apply { start() }
        onStatus("Đang chờ PC kết nối (localabstract:$socketName)...")
    }

    fun stop() {
        if (!running.compareAndSet(true, false)) return
        runCatching { activeEncoder?.stop() }
        activeEncoder = null
        runCatching { activeClientSocket?.close() }
        activeClientSocket = null
        runCatching { serverSocket?.close() }
        serverSocket = null
        runCatching { acceptThread?.join(1500) }
        acceptThread = null
    }

    private fun acceptLoop(ss: LocalServerSocket) {
        while (running.get()) {
            val client = try {
                ss.accept()
            } catch (_: Throwable) {
                break
            }
            if (!clientBusy.compareAndSet(false, true)) {
                Thread({ rejectBusyClient(client) }, "scft-scmr-busy").start()
                continue
            }
            Thread({ serveClient(client) }, "scft-scmr-client").start()
        }
    }

    private fun rejectBusyClient(client: LocalSocket) {
        try {
            client.use { sock ->
                val input = DataInputStream(BufferedInputStream(sock.inputStream))
                val output = DataOutputStream(BufferedOutputStream(sock.outputStream))
                runCatching { MirrorProtocol.readClientHello(input) }
                MirrorProtocol.writeServerHello(
                    output = output,
                    status = MirrorProtocol.HandshakeStatus.BUSY,
                    codec = MirrorProtocol.VideoCodec.H264_ANNEX_B,
                    width = 0,
                    height = 0,
                    rotationDeg = 0,
                    deviceName = Build.MODEL ?: "Android"
                )
            }
        } catch (_: Throwable) {
        }
    }

    private fun serveClient(client: LocalSocket) {
        activeClientSocket = client
        val writeLock = Any()
        var encoder: ScreenEncoder? = null
        try {
            client.use { sock ->
                val input = DataInputStream(BufferedInputStream(sock.inputStream))
                val output = DataOutputStream(BufferedOutputStream(sock.outputStream))

                val hello = MirrorProtocol.readClientHello(input)
                if (hello.version != MirrorProtocol.PROTOCOL_VERSION.toInt()) {
                    MirrorProtocol.writeServerHello(
                        output,
                        MirrorProtocol.HandshakeStatus.UNSUPPORTED_VERSION,
                        MirrorProtocol.VideoCodec.H264_ANNEX_B,
                        0,
                        0,
                        0,
                        Build.MODEL ?: "Android"
                    )
                    return
                }

                val maxDim = max(hello.requestedWidth, hello.requestedHeight)
                    .let { if (it > 0) it else defaultMaxSize }
                val (encW, encH) = computeAlignedSize(displayWidth, displayHeight, maxDim)
                val fps = if (hello.requestedFps in 1..120) hello.requestedFps else defaultFps
                val bitrate = if (hello.requestedBitrate >= 500_000) hello.requestedBitrate else defaultBitrate

                val newEncoder = ScreenEncoder(
                    mediaProjection = mediaProjection,
                    width = encW,
                    height = encH,
                    densityDpi = densityDpi,
                    bitrateBps = bitrate,
                    fps = fps,
                    onEncodedPacket = { frameType, ptsUs, payload ->
                        synchronized(writeLock) {
                            runCatching {
                                MirrorProtocol.writeFrame(output, frameType, ptsUs, payload)
                            }.onFailure {
                                runCatching { sock.close() }
                            }
                        }
                    },
                    onError = {
                        runCatching { sock.close() }
                    }
                )

                try {
                    newEncoder.start()
                    encoder = newEncoder
                    activeEncoder = newEncoder
                } catch (_: Throwable) {
                    MirrorProtocol.writeServerHello(
                        output,
                        MirrorProtocol.HandshakeStatus.ENCODER_ERROR,
                        MirrorProtocol.VideoCodec.H264_ANNEX_B,
                        0,
                        0,
                        0,
                        Build.MODEL ?: "Android"
                    )
                    return
                }

                val deviceName = "${Build.MANUFACTURER} ${Build.MODEL}".trim()
                synchronized(writeLock) {
                    MirrorProtocol.writeServerHello(
                        output = output,
                        status = MirrorProtocol.HandshakeStatus.OK,
                        codec = MirrorProtocol.VideoCodec.H264_ANNEX_B,
                        width = encW,
                        height = encH,
                        rotationDeg = 0,
                        deviceName = deviceName
                    )
                }
                onStatus("Đang chiếu màn hình ($encW×$encH @ ${fps}fps)")

                while (running.get()) {
                    val frame = try {
                        MirrorProtocol.readFrame(input)
                    } catch (_: EOFException) {
                        break
                    }
                    when (frame.frameType) {
                        MirrorProtocol.FrameType.PING -> {
                            synchronized(writeLock) {
                                MirrorProtocol.writeFrame(
                                    output,
                                    MirrorProtocol.FrameType.PONG,
                                    frame.ptsUs,
                                    frame.payload
                                )
                            }
                        }
                        MirrorProtocol.FrameType.REQUEST_KEYFRAME -> encoder?.requestSyncFrame()
                        MirrorProtocol.FrameType.STOP_STREAM -> break
                        else -> break // Reject unexpected/reserved opcodes cleanly
                    }
                }
            }
        } catch (_: Throwable) {
        } finally {
            runCatching { encoder?.stop() }
            activeEncoder = null
            activeClientSocket = null
            clientBusy.set(false)
            if (running.get()) {
                onStatus("Đang chờ PC kết nối (localabstract:$socketName)...")
            }
        }
    }

    private fun computeAlignedSize(srcW: Int, srcH: Int, maxSize: Int): Pair<Int, Int> {
        if (srcW <= 0 || srcH <= 0) return 720 to 1280
        val longest = max(srcW, srcH)
        val (rawW, rawH) = if (maxSize > 0 && longest > maxSize) {
            val scale = maxSize.toDouble() / longest.toDouble()
            (srcW * scale).roundToInt() to (srcH * scale).roundToInt()
        } else {
            srcW to srcH
        }
        fun align16(v: Int): Int {
            val rounded = max(1, (v + 8) / 16) * 16
            return if (maxSize >= 16 && rounded > maxSize) max(1, v / 16) * 16 else rounded
        }
        return align16(rawW) to align16(rawH)
    }
}
