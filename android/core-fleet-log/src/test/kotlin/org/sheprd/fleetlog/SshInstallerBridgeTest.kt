package org.sheprd.fleetlog

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test

class SshInstallerBridgeTest {
    @Test
    fun parsesValidTargets() {
        val a = SshTarget.parse("alice@studio.local")
        assertEquals(SshTarget("alice", "studio.local", 22), a)
        assertEquals("studio.local", a.hostKeyId)
        assertEquals("alice@studio.local", a.displaySpec)

        val b = SshTarget.parse("ssh://bob@10.0.0.5:2222/")
        assertEquals(SshTarget("bob", "10.0.0.5", 2222), b)
        assertEquals("10.0.0.5:2222", b.hostKeyId)

        val c = SshTarget.parse("root@[::1]:2200")
        assertEquals(SshTarget("root", "::1", 2200), c)
        assertEquals("root@[::1]:2200", c.displaySpec)
    }

    @Test(expected = SshInstallerException::class)
    fun rejectsMissingUsername() {
        SshTarget.parse("onlyhost.local")
    }

    @Test(expected = SshInstallerException::class)
    fun rejectsShellInjectionChars() {
        SshTarget.parse("alice@host;whoami")
    }

    @Test
    fun hostRelaySigningMessageMatchesRustFormat() {
        val fp = "01:02:03:04:05:06:07:08:09:0a:0b:0c:0d:0e:0f:10:" +
            "11:12:13:14:15:16:17:18:19:1a:1b:1c:1d:1e:1f:20"
        val msg = SshHostRelaySigning.message(
            fingerprintHex = fp,
            device = "dev1",
            dial = "dialkey",
            tunnel = "tunnelkey",
            signedMs = 0x0102030405060708L,
        )
        assertNotNull(msg)
        val bytes = msg!!
        val prefix = "sheprd-host-relay-v1".toByteArray(Charsets.UTF_8)
        assertTrue(bytes.copyOfRange(0, prefix.size).contentEquals(prefix))
        assertEquals(1.toByte(), bytes[prefix.size])
        assertEquals(0x20.toByte(), bytes[prefix.size + 31])
        assertEquals(0x08.toByte(), bytes.last())
    }

    @Test
    fun bridgeDecodesErrorsWithRuleCode() {
        val bridge = SshInstallerBridge {
            """{"error":{"kind":"ssh","rule":"auth_failed","message":"authentication failed"}}"""
        }
        val err = runCatching { bridge.probeHostKey("example.com") }.exceptionOrNull()
        assertTrue(err is SshInstallerException)
        assertEquals("auth_failed", (err as SshInstallerException).code)
    }
}
