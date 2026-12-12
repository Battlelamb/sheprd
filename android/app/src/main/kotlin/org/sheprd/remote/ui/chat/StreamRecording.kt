package org.sheprd.remote.ui.chat

import android.content.ContentValues
import android.content.Context
import android.os.Environment
import android.os.SystemClock
import android.provider.MediaStore
import android.util.Base64
import android.widget.Toast
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import java.io.IOException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONArray
import org.json.JSONObject
import org.sheprd.fleetlog.FleetLogNative

/** Only the JPEGs already checked and shown by this viewer. The short-lived
 * writer finishes even if the chat leaves composition while it is saving. */
class StreamRecording {
    private data class Picture(val jpeg: ByteArray, val width: Int, val height: Int, val request: Pair<Int, Int>)
    private data class Sample(val tick: Int, val picture: Picture)

    private class Clip(val first: Picture) {
        val started = SystemClock.elapsedRealtime()
        val queue = Channel<Sample>(3)
        @Volatile var end = 216000
        fun tick() = (((SystemClock.elapsedRealtime() - started) * 60 + 500) / 1000).coerceAtMost(216000).toInt()
    }

    private var latest: Picture? = null
    private var active by mutableStateOf<Clip?>(null)
    var saving by mutableStateOf(false)
        private set
    var ready by mutableStateOf(false)
        private set
    val recording get() = active != null
    val request get() = active?.first?.request

    fun accept(jpeg: ByteArray, width: Int, height: Int, params: Pair<Int, Int>) {
        val picture = Picture(jpeg, width, height, params)
        latest = picture
        ready = true
        val clip = active ?: return
        val tick = clip.tick()
        if (tick >= 216000 || clip.first.width != width || clip.first.height != height) {
            stop()
        } else {
            clip.queue.trySend(Sample(tick, picture))
        }
    }

    fun reset() {
        stop()
        latest = null
        ready = false
    }

    fun stop() {
        val clip = active ?: return
        active = null
        saving = true
        clip.end = clip.tick()
        clip.queue.close()
    }

    fun toggle(context: Context) {
        if (recording) return stop()
        val first = latest ?: return
        if (saving) return
        val clip = Clip(first)
        active = clip
        val app = context.applicationContext
        CoroutineScope(Dispatchers.IO).launch {
            val message = try {
                "Saved to Downloads/Sheprd/" + save(app, clip)
            } catch (error: Exception) {
                "Recording failed: " + (error.message ?: "Could not save video")
            }
            clip.queue.cancel()
            withContext(Dispatchers.Main) {
                active = null
                saving = false
                Toast.makeText(app, message, Toast.LENGTH_LONG).show()
            }
        }
    }

    private suspend fun save(context: Context, clip: Clip): String {
        val resolver = context.contentResolver
        val name = "Sheprd-${System.currentTimeMillis()}.mp4"
        val values = ContentValues().apply {
            put(MediaStore.MediaColumns.DISPLAY_NAME, name)
            put(MediaStore.MediaColumns.MIME_TYPE, "video/mp4")
            put(MediaStore.MediaColumns.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS + "/Sheprd")
            put(MediaStore.MediaColumns.IS_PENDING, 1)
        }
        val uri = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values)
            ?: throw IOException("Cannot create recording")
        var published = false
        try {
            val descriptor = resolver.openFileDescriptor(uri, "rw") ?: throw IOException("Cannot open recording")
            android.os.ParcelFileDescriptor.AutoCloseOutputStream(descriptor).use { output ->
                output.write(ByteArray(40))
                val samples = JSONArray()
                var last = -1
                fun append(tick: Int, picture: Picture) {
                    if (tick <= last) return
                    output.write(picture.jpeg)
                    samples.put(JSONArray().put(tick).put(picture.jpeg.size))
                    last = tick
                }
                append(0, clip.first)
                withTimeoutOrNull(3_600_000L) {
                    for (sample in clip.queue) {
                        append(sample.tick, sample.picture)
                        if (samples.length() >= 36000) break
                    }
                }
                val request = JSONObject().put("call", "recording_index")
                    .put("width", clip.first.width).put("height", clip.first.height)
                    .put("samples", samples).put("end", minOf(clip.end, clip.tick()))
                val parts = JSONObject(FleetLogNative.call(request.toString())).getJSONObject("ok")
                fun part(key: String) = Base64.decode(parts.getString(key), Base64.URL_SAFE or Base64.NO_WRAP or Base64.NO_PADDING)
                output.write(part("index"))
                output.channel.position(0)
                output.write(part("header").also { require(it.size == 40) })
            }
            values.clear()
            values.put(MediaStore.MediaColumns.IS_PENDING, 0)
            if (resolver.update(uri, values, null, null) != 1) throw IOException("Cannot publish recording")
            published = true
            return name
        } finally {
            if (!published) resolver.delete(uri, null, null)
        }
    }
}
