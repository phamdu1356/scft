package com.scft.mirroragent

import android.hardware.display.DisplayManager
import android.hardware.display.VirtualDisplay
import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaFormat
import android.media.projection.MediaProjection
import android.os.Bundle
import android.view.Surface
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Configures a hardware/system H.264 MediaCodec Surface bound to a MediaProjection VirtualDisplay.
 */
class ScreenEncoder(
    private val mediaProjection: MediaProjection,
    val width: Int,
    val height: Int,
    private val densityDpi: Int,
    private val bitrateBps: Int,
    private val fps: Int,
    private val onEncodedPacket: (frameType: Byte, ptsUs: Long, data: ByteArray) -> Unit,
    private val onError: (Throwable) -> Unit
) {
    private var codec: MediaCodec? = null
    private var inputSurface: Surface? = null
    private var virtualDisplay: VirtualDisplay? = null
    private val running = AtomicBoolean(false)
    private var worker: Thread? = null

    fun start() {
        if (!running.compareAndSet(false, true)) return

        val format = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, width, height).apply {
            setInteger(
                MediaFormat.KEY_COLOR_FORMAT,
                MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface
            )
            setInteger(MediaFormat.KEY_BIT_RATE, bitrateBps)
            setInteger(MediaFormat.KEY_FRAME_RATE, fps)
            setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 2)
        }

        val mc = MediaCodec.createEncoderByType(MediaFormat.MIMETYPE_VIDEO_AVC)
        mc.configure(format, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
        val surface = mc.createInputSurface()
        mc.start()

        val vd = mediaProjection.createVirtualDisplay(
            "SCFT-Mirror",
            width,
            height,
            densityDpi,
            DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR,
            surface,
            null,
            null
        )

        codec = mc
        inputSurface = surface
        virtualDisplay = vd

        worker = Thread({ drainLoop(mc) }, "scft-h264-drain").apply { start() }
    }

    fun requestSyncFrame() {
        val mc = codec ?: return
        runCatching {
            val params = Bundle().apply {
                putInt(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME, 0)
            }
            mc.setParameters(params)
        }
    }

    fun stop() {
        if (!running.compareAndSet(true, false)) return
        runCatching { codec?.signalEndOfInputStream() }
        runCatching { worker?.join(1500) }
        worker = null
        runCatching { virtualDisplay?.release() }
        virtualDisplay = null
        runCatching { codec?.stop() }
        runCatching { codec?.release() }
        codec = null
        runCatching { inputSurface?.release() }
        inputSurface = null
    }

    private fun drainLoop(mc: MediaCodec) {
        val info = MediaCodec.BufferInfo()
        try {
            while (running.get()) {
                val outIndex = mc.dequeueOutputBuffer(info, 25_000)
                when {
                    outIndex == MediaCodec.INFO_TRY_AGAIN_LATER -> Unit
                    outIndex == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED -> {
                        val fmt = mc.outputFormat
                        val csd0 = fmt.getByteBuffer("csd-0")?.duplicate()
                        val csd1 = fmt.getByteBuffer("csd-1")?.duplicate()
                        if (csd0 != null) {
                            val b0 = ByteArray(csd0.remaining()).also { csd0.get(it) }
                            val b1 = csd1?.let { buf ->
                                ByteArray(buf.remaining()).also { buf.get(it) }
                            } ?: ByteArray(0)
                            onEncodedPacket(MirrorProtocol.FrameType.VIDEO_CONFIG, 0L, b0 + b1)
                        }
                    }
                    outIndex >= 0 -> {
                        try {
                            val outBuf = mc.getOutputBuffer(outIndex)
                            if (outBuf != null && info.size > 0) {
                                outBuf.position(info.offset)
                                outBuf.limit(info.offset + info.size)
                                val data = ByteArray(info.size)
                                outBuf.get(data)
                                val frameType = when {
                                    (info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG) != 0 ->
                                        MirrorProtocol.FrameType.VIDEO_CONFIG
                                    (info.flags and MediaCodec.BUFFER_FLAG_KEY_FRAME) != 0 ->
                                        MirrorProtocol.FrameType.VIDEO_KEYFRAME
                                    else -> MirrorProtocol.FrameType.VIDEO_DELTA
                                }
                                onEncodedPacket(frameType, info.presentationTimeUs, data)
                            }
                            if ((info.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM) != 0) {
                                break
                            }
                        } finally {
                            mc.releaseOutputBuffer(outIndex, false)
                        }
                    }
                }
            }
        } catch (t: Throwable) {
            if (running.get()) {
                onError(t)
            }
        }
    }
}
