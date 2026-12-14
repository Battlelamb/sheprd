package org.sheprd.vault

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class VaultMatchingTests {
    private val studio = "dev-studio"
    private val request = VaultRequest(
        id = "rq-1",
        pane = "p-12",
        workspace = "w3",
        computer = "Studio",
        repository = "https://github.com/org/app",
        key = "STRIPE_TEST_KEY",
        dest = "env-file:.env.test.local",
    )

    private fun entry(
        name: String = "STRIPE_TEST_KEY",
        anyComputer: Boolean = false,
        computers: List<String> = emptyList(),
        repositories: List<String> = emptyList(),
    ) = VaultEntry(
        id = "id-$name",
        name = name,
        scope = VaultScope(anyComputer, computers, repositories),
        created = 1,
        updated = 1,
        sealed = "",
    )

    @Test
    fun anyComputerWithTheSameNameMatches() {
        assertTrue(VaultMatching.matches(entry(anyComputer = true), request, studio))
    }

    @Test
    fun aComputerScopeMatchesOnlyThatDevice() {
        assertTrue(VaultMatching.matches(entry(computers = listOf("other", studio)), request, studio))
        assertEquals(setOf(VaultMismatch.COMPUTER), VaultMatching.mismatches(entry(computers = listOf("other")), request, studio))
    }

    @Test
    fun anEmptyScopeIsNeverOfferedOnItsOwn() {
        assertEquals(setOf(VaultMismatch.COMPUTER), VaultMatching.mismatches(entry(), request, studio))
    }

    @Test
    fun theNameMustEqualTheKeyExactly() {
        assertEquals(setOf(VaultMismatch.NAME), VaultMatching.mismatches(entry("stripe_test_key", anyComputer = true), request, studio))
        assertEquals(setOf(VaultMismatch.NAME), VaultMatching.mismatches(entry("STRIPE_KEY", anyComputer = true), request, studio))
    }

    @Test
    fun repositoriesMatchExactlyAfterTrimming() {
        val listed = entry(anyComputer = true, repositories = listOf("  https://github.com/org/app  "))
        assertTrue(VaultMatching.matches(listed, request, studio))
        assertTrue(VaultMatching.matches(listed, request.copy(repository = " https://github.com/org/app\n"), studio))
        assertEquals(
            setOf(VaultMismatch.REPOSITORY),
            VaultMatching.mismatches(listed, request.copy(repository = "https://github.com/org/infra"), studio),
        )
        assertEquals(
            setOf(VaultMismatch.REPOSITORY),
            VaultMatching.mismatches(listed, request.copy(repository = "https://github.com/org/app.git"), studio),
        )
    }

    @Test
    fun aRepositoryScopeRefusesARequestWithNoRepository() {
        val listed = entry(anyComputer = true, repositories = listOf("https://github.com/org/app"))
        assertEquals(setOf(VaultMismatch.REPOSITORY), VaultMatching.mismatches(listed, request.copy(repository = null), studio))
        // An entry listing none takes any repository, or none.
        assertTrue(VaultMatching.matches(entry(anyComputer = true), request.copy(repository = null), studio))
    }

    @Test
    fun everyReasonIsReported() {
        val wrong = entry("OTHER", computers = listOf("x"), repositories = listOf("https://github.com/org/infra"))
        assertEquals(VaultMismatch.entries.toSet(), VaultMatching.mismatches(wrong, request, studio))
    }

    @Test
    fun matchPicksTheEntryThatFits() {
        val file = VaultFile(entries = listOf(entry("OTHER", anyComputer = true), entry(computers = listOf(studio))))
        assertEquals("id-STRIPE_TEST_KEY", VaultMatching.match(file, request, studio)?.id)
        assertNull(VaultMatching.match(file, request, "dev-laptop"))
    }

    @Test
    fun aCardFindsItsRequestByPaneKeyAndDestination() {
        val others = listOf(
            request.copy(id = "other-pane", pane = "p-1"),
            request.copy(id = "other-key", key = "OTHER"),
            request.copy(id = "other-dest", dest = "env"),
        )
        assertNull(VaultMatching.request(others, "p-12", "STRIPE_TEST_KEY", "env-file:.env.test.local"))
        val all = others + request
        assertEquals("rq-1", VaultMatching.request(all, "p-12", "STRIPE_TEST_KEY", " env-file:.env.test.local ")?.id)
        assertEquals("other-dest", VaultMatching.request(all, "p-12", "STRIPE_TEST_KEY", "env")?.id)
    }

    @Test
    fun aCardWithoutADestinationTakesThePanesRequestForItsKey() {
        assertEquals("rq-1", VaultMatching.request(listOf(request), "p-12", "STRIPE_TEST_KEY", "")?.id)
    }

    @Test
    fun `a command's request answers only its own card`() {
        val command = request.copy(id = "cmd-1", source = VaultRequestSource.COMMAND)
        assertNull(VaultMatching.request(listOf(command), "p-12", request.key, request.dest))
        assertEquals("cmd-1", VaultMatching.request(listOf(request, command), "p-12", request.key, request.dest, "cmd-1")?.id)
        assertNull(VaultMatching.request(listOf(request), "p-12", request.key, request.dest, "cmd-1"))
    }

    @Test
    fun receiptsAreWorded() {
        assertEquals("Written to .env.local", VaultWording.written("env-file:.env.local"))
        assertEquals("Written to .secrets/deploy_key", VaultWording.written("file:.secrets/deploy_key"))
        assertEquals("Saved for agents started on this computer", VaultWording.written("env"))
        assertTrue(VaultWording.written("keychain:stripe").contains("stripe"))
        for (reason in VaultRefusal.entries) assertFalse(VaultWording.refusal(reason).isBlank())
        assertTrue(VaultWording.refusal(VaultRefusal.NOT_IGNORED).contains("ignore"))
        assertEquals(".env.local (env file)", VaultWording.destination("env-file:.env.local"))
    }
}
