package org.sheprd.tunnel

import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test
import org.sheprd.tunnel.Tunnel.Failure
import org.sheprd.tunnel.Tunnel.Transport

class TunnelStateTests {
    private fun cipher(byte: Byte) = Noise.CipherState(ByteArray(32) { byte })

    private fun pair() = Transport(cipher(1), cipher(2)) to Transport(cipher(2), cipher(1))

    @Test
    fun closeIsDirectional() {
        val (a, b) = pair()
        assertEquals(Transport.Opened.Closed, b.open(a.sealClose()))
        assertThrows(Failure.Closed::class.java) { a.sealClose() }
        assertThrows(Failure.Closed::class.java) { a.seal(byteArrayOf()) }
        assertEquals(Transport.Opened.Data(byteArrayOf(7)), a.open(b.seal(byteArrayOf(7))))
        assertEquals(Transport.Opened.Closed, a.open(b.sealClose()))
        assertThrows(Failure.Closed::class.java) { b.seal(byteArrayOf()) }
    }

    @Test
    fun openPastCloseIsTerminal() {
        val (a, b) = pair()
        val close = a.sealClose()
        assertEquals(Transport.Opened.Closed, b.open(close))
        assertThrows(Failure.Closed::class.java) { b.open(close) }
        assertThrows(Failure.Closed::class.java) { b.sealClose() }
    }

    @Test
    fun failedOpenEndsBothDirections() {
        fun authenticated(plain: ByteArray) = cipher(1).encrypt(plain, byteArrayOf())
        val cases = listOf(
            ByteArray(271) to Failure.Malformed::class.java,
            ByteArray(16_657) to Failure.Malformed::class.java,
            ByteArray(272) to Failure.Record::class.java,
            authenticated(ByteArray(255) + byteArrayOf(1)) to Failure.Malformed::class.java, // Nonzero padding.
            authenticated(byteArrayOf(0, 0x40, 1) + ByteArray(16_637)) to Failure.Malformed::class.java, // 16,385 bytes.
        )
        for ((record, expected) in cases) {
            val (a, b) = pair()
            val good = a.seal(byteArrayOf())
            assertThrows(expected) { b.open(record) }
            assertThrows(Failure.Closed::class.java) { b.seal(byteArrayOf()) }
            assertThrows(Failure.Closed::class.java) { b.sealClose() }
            assertThrows(Failure.Closed::class.java) { b.open(good) }
        }
    }

    @Test
    fun recordBoundaries() {
        for ((length, size) in listOf(0 to 272, 16_384 to 16_656)) {
            val (a, b) = pair()
            assertThrows(Failure.FrameTooLong::class.java) { a.seal(ByteArray(16_385)) }
            val data = ByteArray(length) { 42 }
            val record = a.seal(data)
            assertEquals(size, record.size)
            assertEquals(Transport.Opened.Data(data), b.open(record))
            assertThrows(Failure.Record::class.java) { b.open(record) }
            assertThrows(Failure.Closed::class.java) { b.sealClose() }
        }
    }

    @Test
    fun rejectsLengthPrefixWithoutBody() {
        val answer = Tunnel.Frame.Decoder()
        answer.push(byteArrayOf(0, 50))
        assertThrows(Failure.Malformed::class.java) { answer.next(Tunnel.ANSWER_LENGTH..Tunnel.ANSWER_LENGTH) }
        val decoder = Tunnel.Frame.Decoder()
        decoder.push(byteArrayOf(0x41, 0x11))
        assertThrows(Failure.Malformed::class.java) { decoder.next(Transport.RECORD_LENGTHS) }
    }
}
