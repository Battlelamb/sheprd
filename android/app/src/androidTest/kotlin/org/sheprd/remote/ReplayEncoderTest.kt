package org.sheprd.remote

import android.content.Context
import android.media.MediaMetadataRetriever
import androidx.test.core.app.ApplicationProvider
import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Test
import org.sheprd.remote.ui.settings.ReplayEncoder

class ReplayEncoderTest {
    @Test fun holdsTheFinalFrameWithoutRenderingItAgain() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val cover = context.resources.openRawResource(R.raw.you_card_demo_replay).use { it.readBytes() }
        val output = File.createTempFile("replay", ".mp4", context.cacheDir)
        val frames = mutableListOf<Int>()
        val metadata = MediaMetadataRetriever()
        try {
            ReplayEncoder.encode(output, frame = { frames.add(it); cover }, checkActive = {})
            assertEquals((0..48).toList(), frames)
            metadata.setDataSource(output.path)
            assertEquals("720", metadata.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_WIDTH))
            assertEquals("1280", metadata.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_HEIGHT))
            assertEquals("6000", metadata.extractMetadata(MediaMetadataRetriever.METADATA_KEY_DURATION))
        } finally {
            metadata.release()
            output.delete()
        }
    }
}
