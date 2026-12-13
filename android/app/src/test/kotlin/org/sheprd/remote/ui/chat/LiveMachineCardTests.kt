package org.sheprd.remote.ui.chat

import java.io.IOException
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertFalse
import org.junit.Assert.assertSame
import org.junit.Test

class LiveMachineCardTests {
    @Test
    fun replacingTheViewerDoesNotReportAStreamFailure() = runTest {
        var stopped = false
        val oldViewer = launch(start = CoroutineStart.UNDISPATCHED) {
            loadViewerFrame { runCatching { awaitCancellation() } }.onFailure { stopped = true }
        }
        oldViewer.cancelAndJoin()
        assertFalse(stopped)
    }

    @Test
    fun aDisconnectedStreamStillReportsItsFailure() = runTest {
        val disconnect = IOException("stream closed")
        val result = loadViewerFrame { Result.failure(disconnect) }
        assertSame(disconnect, result.exceptionOrNull())
    }
}
