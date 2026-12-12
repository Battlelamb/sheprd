package org.sheprd.remote.ui.settings

import android.graphics.BitmapFactory
import android.media.Image
import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaFormat
import android.media.MediaMuxer
import java.io.File

/** Encode one frame at a time, then hold the result for three seconds. Runs off the UI thread. */
internal object ReplayEncoder {
    private const val WIDTH = 720
    private const val HEIGHT = 1280
    private const val FPS = 16
    const val REVEAL = 3 * FPS
    private const val FRAMES = 6 * FPS
    private const val PIXELS = WIDTH * HEIGHT

    fun encode(file: File, frame: (Int) -> ByteArray, checkActive: () -> Unit) {
        val format = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, WIDTH, HEIGHT).apply {
            setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatYUV420Flexible)
            setInteger(MediaFormat.KEY_BIT_RATE, 4_000_000)
            setInteger(MediaFormat.KEY_FRAME_RATE, FPS)
            setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 1)
            setInteger(MediaFormat.KEY_COLOR_STANDARD, MediaFormat.COLOR_STANDARD_BT601_NTSC)
            setInteger(MediaFormat.KEY_COLOR_RANGE, MediaFormat.COLOR_RANGE_LIMITED)
        }
        val codec = MediaCodec.createEncoderByType(MediaFormat.MIMETYPE_VIDEO_AVC)
        try {
            codec.configure(format, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
            codec.start()
            val muxer = MediaMuxer(file.path, MediaMuxer.OutputFormat.MUXER_OUTPUT_MPEG_4)
            try {
                write(codec, muxer, frame, checkActive)
                muxer.stop()
            } finally {
                muxer.release()
            }
        } finally {
            codec.release()
        }
    }

    private fun write(codec: MediaCodec, muxer: MediaMuxer, frame: (Int) -> ByteArray, checkActive: () -> Unit) {
        val info = MediaCodec.BufferInfo()
        val pixels = IntArray(PIXELS)
        val yuv = ByteArray(PIXELS * 3 / 2)
        var track = -1
        var next = 0
        var idle = 0
        while (true) {
            checkActive()
            check(idle++ < 500) { "Video encoder stopped responding." }
            val slot = if (next <= FRAMES) codec.dequeueInputBuffer(5_000) else -1
            if (slot >= 0) {
                idle = 0
                val timestamp = next * 1_000_000L / FPS
                if (next == FRAMES) {
                    codec.queueInputBuffer(slot, 0, 0, timestamp, MediaCodec.BUFFER_FLAG_END_OF_STREAM)
                } else {
                    if (next <= REVEAL) {
                        val png = frame(next)
                        val image = checkNotNull(BitmapFactory.decodeByteArray(png, 0, png.size))
                        try {
                            require(image.width == WIDTH && image.height == HEIGHT)
                            image.getPixels(pixels, 0, WIDTH, 0, 0, WIDTH, HEIGHT)
                            convert(pixels, yuv)
                        } finally {
                            image.recycle()
                        }
                    }
                    val input = checkNotNull(codec.getInputImage(slot)) { "This phone cannot encode the video." }
                    fill(input, yuv)
                    codec.queueInputBuffer(slot, 0, yuv.size, timestamp, 0)
                }
                next++
            }
            when (val output = codec.dequeueOutputBuffer(info, if (slot < 0) 10_000L else 0L)) {
                MediaCodec.INFO_OUTPUT_FORMAT_CHANGED -> {
                    track = muxer.addTrack(codec.outputFormat)
                    muxer.start()
                }
                in 0..Int.MAX_VALUE -> {
                    idle = 0
                    if (info.size > 0 && info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG == 0) {
                        muxer.writeSampleData(track, checkNotNull(codec.getOutputBuffer(output)), info)
                    }
                    codec.releaseOutputBuffer(output, false)
                    if (info.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM != 0) return
                }
            }
        }
    }

    // BT.601 limited-range planar YUV. Chroma is sampled once per 2x2 block.
    private fun convert(rgb: IntArray, dst: ByteArray) {
        var uv = PIXELS
        for (i in rgb.indices) {
            val pixel = rgb[i]
            val r = (pixel shr 16) and 255
            val g = (pixel shr 8) and 255
            val b = pixel and 255
            dst[i] = (16 + ((66 * r + 129 * g + 25 * b + 128) shr 8)).toByte()
            if (i % 2 == 0 && i / WIDTH % 2 == 0) {
                dst[uv] = (128 + ((-38 * r - 74 * g + 112 * b + 128) shr 8)).toByte()
                dst[uv + PIXELS / 4] = (128 + ((112 * r - 94 * g - 18 * b + 128) shr 8)).toByte()
                uv++
            }
        }
    }

    /** Hardware encoders can expose either planar or interleaved chroma, with padded rows. */
    private fun fill(image: Image, bytes: ByteArray) {
        var offset = 0
        image.planes.forEachIndexed { index, plane ->
            val width = if (index == 0) WIDTH else WIDTH / 2
            val height = if (index == 0) HEIGHT else HEIGHT / 2
            val buffer = plane.buffer
            val start = buffer.position()
            val stride = plane.pixelStride
            repeat(height) { row ->
                val base = start + row * plane.rowStride
                if (stride == 1) {
                    buffer.position(base)
                    buffer.put(bytes, offset, width)
                } else {
                    for (x in 0 until width) buffer.put(base + x * stride, bytes[offset + x])
                }
                offset += width
            }
        }
    }
}
