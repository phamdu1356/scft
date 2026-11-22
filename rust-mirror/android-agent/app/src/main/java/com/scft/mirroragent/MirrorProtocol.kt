package com.scft.mirroragent

import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.IOException
import java.nio.ByteBuffer
import java.nio.ByteOrder

/**
 * Binary SCMR v1 wire protocol matching Rust `crates/mirror-protocol/src/wire.rs`.
 */
object MirrorProtocol {
    val MAGIC = byteArrayOf('S'.code.toByte(), 'C'.code.toByte(), 'M'.code.toByte(), 'R'.code.toByte())
    const val PROTOCOL_VERSION: Short = 1
    const val DEFAULT_SOCKET_NAME = "scft_mirror_v1"
    const val MAX_FRAME_PAYLOAD = 8 * 1024 * 1024
    const val MAX_DEVICE_NAME_LEN = 128

    object HandshakeStatus {
        const val OK: Byte = 0
        const val CONSENT_REQUIRED: Byte = 1
        const val BUSY: Byte = 2
        const val UNSUPPORTED_VERSION: Byte = 3
        const val ENCODER_ERROR: Byte = 4
    }

    object VideoCodec {
        const val H264_ANNEX_B: Byte = 1
        const val RAW_RGBA: Byte = 2
    }

    object FrameType {
        const val VIDEO_CONFIG: Byte = 0x01
        const val VIDEO_KEYFRAME: Byte = 0x02
        const val VIDEO_DELTA: Byte = 0x03
        const val RAW_RGBA_FRAME: Byte = 0x04
        const val PING: Byte = 0x10
        const val PONG: Byte = 0x11
        const val STREAM_META: Byte = 0x12
        const val REQUEST_KEYFRAME: Byte = 0x20
        const val STOP_STREAM: Byte = 0x21
    }

    data class ClientHello(
        val version: Int,
        val sessionToken: Long,
        val requestedWidth: Int,
        val requestedHeight: Int,
        val requestedFps: Int,
        val requestedBitrate: Int,
        val flags: Int
    )

    data class Frame(
        val frameType: Byte,
        val flags: Byte,
        val ptsUs: Long,
        val payload: ByteArray
    )

    @Throws(IOException::class)
    fun readClientHello(input: DataInputStream): ClientHello {
        val magic = ByteArray(4)
        input.readFully(magic)
        if (!magic.contentEquals(MAGIC)) {
            throw IOException("Invalid SCMR magic")
        }
        val version = input.readUnsignedShort()
        val sessionToken = input.readLong()
        val reqWidth = input.readInt()
        val reqHeight = input.readInt()
        val reqFps = input.readUnsignedShort()
        val reqBitrate = input.readInt()
        val flags = input.readUnsignedShort()
        return ClientHello(
            version = version,
            sessionToken = sessionToken,
            requestedWidth = reqWidth,
            requestedHeight = reqHeight,
            requestedFps = reqFps,
            requestedBitrate = reqBitrate,
            flags = flags
        )
    }

    @Throws(IOException::class)
    fun writeServerHello(
        output: DataOutputStream,
        status: Byte,
        codec: Byte,
        width: Int,
        height: Int,
        rotationDeg: Int,
        deviceName: String
    ) {
        val rawName = trimUtf8(deviceName, MAX_DEVICE_NAME_LEN)
        output.write(MAGIC)
        output.writeShort(PROTOCOL_VERSION.toInt())
        output.writeByte(status.toInt())
        output.writeByte(codec.toInt())
        output.writeInt(width)
        output.writeInt(height)
        output.writeShort(rotationDeg)
        output.writeShort(rawName.size)
        output.write(rawName)
        output.flush()
    }

    @Throws(IOException::class)
    fun writeFrame(
        output: DataOutputStream,
        frameType: Byte,
        ptsUs: Long,
        payload: ByteArray,
        flags: Byte = 0
    ) {
        if (payload.size > MAX_FRAME_PAYLOAD) {
            throw IOException("Frame payload exceeds MAX_FRAME_PAYLOAD: ${payload.size}")
        }
        val hdr = ByteBuffer.allocate(16).order(ByteOrder.BIG_ENDIAN)
        hdr.put(frameType)
        hdr.put(flags)
        hdr.putShort(0) // reserved
        hdr.putLong(ptsUs)
        hdr.putInt(payload.size)
        output.write(hdr.array())
        if (payload.isNotEmpty()) {
            output.write(payload)
        }
        output.flush()
    }

    @Throws(IOException::class)
    fun readFrame(input: DataInputStream): Frame {
        val hdrBytes = ByteArray(16)
        input.readFully(hdrBytes)
        val hdr = ByteBuffer.wrap(hdrBytes).order(ByteOrder.BIG_ENDIAN)
        val frameType = hdr.get()
        val flags = hdr.get()
        val reserved = hdr.getShort().toInt() and 0xFFFF
        if (reserved != 0) {
            throw IOException("Non-zero reserved frame header field: $reserved")
        }
        val ptsUs = hdr.getLong()
        val payloadLenLong = hdr.getInt().toLong() and 0xFFFF_FFFFL
        if (payloadLenLong > MAX_FRAME_PAYLOAD.toLong()) {
            throw IOException("Frame payload exceeds MAX_FRAME_PAYLOAD: $payloadLenLong")
        }
        val payloadLen = payloadLenLong.toInt()
        val payload = ByteArray(payloadLen)
        if (payloadLen > 0) {
            input.readFully(payload)
        }
        return Frame(frameType, flags, ptsUs, payload)
    }

    fun encodeStreamMeta(width: Int, height: Int, rotationDeg: Int): ByteArray {
        val buf = ByteBuffer.allocate(10).order(ByteOrder.BIG_ENDIAN)
        buf.putInt(width)
        buf.putInt(height)
        buf.putShort(rotationDeg.toShort())
        return buf.array()
    }

    private fun trimUtf8(text: String, maxBytes: Int): ByteArray {
        val full = text.toByteArray(Charsets.UTF_8)
        if (full.size <= maxBytes) return full
        var len = maxBytes
        while (len > 0 && (full[len].toInt() and 0xC0) == 0x80) {
            len--
        }
        return full.copyOf(len)
    }
}
