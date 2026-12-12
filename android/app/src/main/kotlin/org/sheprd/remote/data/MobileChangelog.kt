package org.sheprd.remote.data

import android.util.AtomicFile
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import okhttp3.OkHttpClient
import org.sheprd.model.SheprdJson
import java.io.File
import java.io.IOException
import java.util.concurrent.TimeUnit

@Serializable
internal data class MobileChange(val kind: String, val text: String)

@Serializable
internal data class MobileRelease(
    val version: String? = null,
    val build: String? = null,
    val builds: Int? = null,
    val date: String? = null,
    val changes: List<MobileChange>,
) {
    val id: String get() = version ?: "beta"
}

internal object MobileChangelog {
    private const val FILE = "android-changelog.json"
    private const val LIMIT = 512 * 1024
    private val http by lazy {
        OkHttpClient.Builder().followRedirects(false).callTimeout(10, TimeUnit.SECONDS).build()
    }

    fun decode(data: ByteArray): List<MobileRelease> {
        require(data.size <= LIMIT)
        val releases = SheprdJson.decodeFromString<List<MobileRelease>>(data.decodeToString())
        require(releases.size in 1..21 && releases.distinctBy { it.id }.size == releases.size)
        releases.forEachIndexed { index, release ->
            if (release.builds != null) {
                require(index == 0 && release.builds > 0 && release.version == null && release.build == null)
            } else {
                require(!release.version.isNullOrBlank() && !release.build.isNullOrBlank())
            }
        }
        return releases
    }

    suspend fun load(directory: File, cached: Boolean): List<MobileRelease> = withContext(Dispatchers.IO) {
        val file = AtomicFile(File(directory, FILE))
        if (cached) {
            return@withContext file.openRead().use {
                require(it.channel.size() <= LIMIT)
                decode(it.readBytes())
            }
        }
        val data = http.boundedGet("https://sheprd.org/$FILE", LIMIT) ?: throw IOException("No changelog")
        val releases = decode(data)
        try {
            val out = file.startWrite()
            try {
                out.write(data)
                file.finishWrite(out)
            } catch (e: IOException) {
                file.failWrite(out)
            }
        } catch (_: IOException) {
            // The new notes are still usable if the cache is full.
        }
        releases
    }
}
