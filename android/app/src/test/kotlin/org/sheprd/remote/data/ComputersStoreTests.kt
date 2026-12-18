package org.sheprd.remote.data

import java.io.File
import java.io.IOException
import java.nio.file.Files
import java.util.concurrent.Callable
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.sheprd.model.Computer
import org.sheprd.model.Fingerprint
import org.sheprd.model.RelayRecord

class ComputersStoreTests {
    private fun tempDir(): File = Files.createTempDirectory("sheprd-computers-test").toFile()

    private fun computer(
        id: String,
        name: String = "Mac-$id",
        hexChar: Char = 'A',
        tags: List<String> = emptyList(),
        relay: RelayRecord? = null,
    ) = Computer(
        device = id,
        name = name,
        origins = listOf("https://192.168.1.10:8443"),
        fingerprint = Fingerprint(hexChar.toString().repeat(64)),
        keyRef = "sheprd-device-$id",
        tags = tags,
        relay = relay,
    )

    @Test
    fun saveAndLoadPersistsPrimaryAndBackupWithoutTempFiles() {
        val dir = tempDir()
        try {
            val file = File(dir, "computers.json")
            val store = ComputersStore(file)
            assertEquals(emptyList<Computer>(), store.load())

            val saved = listOf(computer("dev-1", hexChar = 'A'), computer("dev-2", hexChar = 'B'))
            assertTrue(store.save(saved))
            assertEquals(saved, store.load())
            assertTrue(file.isFile)
            assertTrue(File(dir, "computers.json.bak").isFile)
            assertFalse(File(dir, "computers.json.tmp").exists())
            assertFalse(File(dir, "computers.json.bak.tmp").exists())
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun loadSeedsBackupForExistingLegacyFile() {
        val dir = tempDir()
        try {
            val file = File(dir, "computers.json")
            val backup = File(dir, "computers.json.bak")
            val pc = computer("legacy-1", hexChar = 'C')
            val initial = ComputersStore(file)
            assertTrue(initial.save(listOf(pc)))
            assertTrue(backup.delete())
            assertFalse(backup.exists())

            val reopened = ComputersStore(file)
            assertEquals(listOf(pc), reopened.load())
            assertTrue(backup.isFile)
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun truncatedCorruptedOrMissingPrimaryRecoversFromBackupAndHealsPrimary() {
        val dir = tempDir()
        try {
            val file = File(dir, "computers.json")
            val store = ComputersStore(file)
            val saved = listOf(computer("dev-1", hexChar = '1'), computer("dev-2", hexChar = '2'))
            assertTrue(store.save(saved))

            // 0-byte truncation (classic unsynced O_TRUNC before OS reboot)
            file.writeText("")
            assertEquals(saved, ComputersStore(file).load())
            assertEquals(saved, ComputersStore(file).load())

            // Partial JSON corruption
            file.writeText("""[{"device":"dev-1","name":"trun""")
            assertEquals(saved, ComputersStore(file).load())
            assertTrue(file.readText().contains("dev-2"))

            // Primary missing altogether
            assertTrue(file.delete())
            assertEquals(saved, ComputersStore(file).load())
            assertTrue(file.isFile)
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun forgettingLastComputerClearsBackupToo() {
        val dir = tempDir()
        try {
            val file = File(dir, "computers.json")
            val store = ComputersStore(file)
            val pc = computer("dev-only", hexChar = 'D')
            assertTrue(store.save(listOf(pc)))

            store.mutate { current -> current.filterNot { it.device == pc.device } to Unit }
            assertEquals(emptyList<Computer>(), store.load())

            // Even if primary is later damaged, the forgotten computer does not resurrect from backup.
            file.writeText("")
            assertEquals(emptyList<Computer>(), ComputersStore(file).load())
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun failedBackupWriteDeletesStaleBackupSoForgottenComputerCannotResurrect() {
        val dir = tempDir()
        try {
            val file = File(dir, "computers.json")
            val backup = File(dir, "computers.json.bak")
            val forgotten = computer("dev-forgotten", hexChar = 'F').copy(
                keyKind = Computer.KeyKind.SOFTWARE,
                keyRef = "software-private-key-material",
            )
            val kept = computer("dev-kept", hexChar = '9')

            var failBackup = false
            val store = ComputersStore(
                file = file,
                writeFile = { target, bytes ->
                    if (failBackup && target == backup) throw IOException("Simulated ENOSPC on backup")
                    ComputersStore.writeAtomicFile(target, bytes)
                },
            )
            assertTrue(store.save(listOf(forgotten, kept)))
            assertTrue(backup.isFile)

            // Forgetting while the backup write fails removes the stale backup and still updates primary.
            failBackup = true
            store.mutate { current -> current.filterNot { it.device == forgotten.device } to Unit }
            assertFalse("Stale backup must be deleted when backup update fails", backup.exists())
            assertEquals(listOf(kept), store.load())

            // Even if primary is later truncated before backup is re-seeded, the forgotten computer never returns.
            file.writeText("")
            assertEquals(emptyList<Computer>(), ComputersStore(file).load())
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun failedBackupAndPrimaryWritesAfterRecoveryPreserveLastReadableBackup() {
        val dir = tempDir()
        try {
            val file = File(dir, "computers.json")
            val backup = File(dir, "computers.json.bak")
            val original = listOf(computer("dev-1", hexChar = 'A'), computer("dev-2", hexChar = 'B'))
            assertTrue(ComputersStore(file).save(original))

            // Corrupt primary and simulate a full disk where every write fails (repair, backup, primary).
            file.writeText("")
            val fullDiskStore = ComputersStore(
                file = file,
                writeFile = { _, _ -> throw IOException("Simulated ENOSPC") },
            )
            assertEquals(original, fullDiskStore.load())
            assertTrue(backup.isFile)

            // A later mutation whose backup and primary writes both fail must keep the backup intact.
            fullDiskStore.mutate { current ->
                current.map { it.copy(tags = listOf("new-tag")) } to Unit
            }
            assertTrue("Last readable backup must remain when primary write fails", backup.isFile)
            assertEquals(original, ComputersStore(file).load())
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun failedBackupDeletionAfterPrimaryWriteReportsFailure() {
        val dir = tempDir()
        try {
            val file = File(dir, "computers.json")
            val backup = File(dir, "computers.json.bak")
            val original = listOf(computer("dev-1", hexChar = 'A'))
            assertTrue(ComputersStore(file).save(original))

            // Replace backup path with a non-empty directory so deleting it fails after primary write.
            assertTrue(backup.delete())
            assertTrue(backup.mkdir())
            File(backup, "blocker").writeText("locked")

            val store = ComputersStore(
                file = file,
                writeFile = { target, bytes ->
                    if (target == backup) throw IOException("Backup path blocked")
                    ComputersStore.writeAtomicFile(target, bytes)
                },
            )
            assertFalse(store.save(emptyList()))
            assertEquals(emptyList<Computer>(), ComputersStore(file).load())
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun unreadableStoreWithoutBackupIsNeverClobberedByBackgroundMutation() {
        val dir = tempDir()
        try {
            val file = File(dir, "computers.json")
            val corrupt = """[{"device":"dev-1","broken":"""
            file.writeText(corrupt)

            val warnings = mutableListOf<String>()
            val store = ComputersStore(file, logWarning = { msg, _ -> warnings.add(msg) })

            // Background update (fallback = null) refuses to overwrite the corrupt file with `[]`.
            val result = store.mutate { current ->
                current.map { it.copy(name = "Updated") } to "done"
            }
            assertNull(result)
            assertEquals(corrupt, file.readText())
            assertTrue(warnings.isNotEmpty())

            // Explicit pairing (fallback != null) can recover and persist the new computer.
            val fresh = computer("dev-new", hexChar = 'E')
            store.mutate(fallback = emptyList()) { existing -> (existing + fresh) to Unit }
            assertEquals(listOf(fresh), store.load())
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun concurrentMutationsAndReadsNeverLoseUpdatesOrSeeEmptyList() {
        val dir = tempDir()
        try {
            val file = File(dir, "computers.json")
            val store = ComputersStore(file)
            val initial = (0 until 4).map { i ->
                computer("dev-$i", hexChar = ('A'.code + i).toChar())
            }
            assertTrue(store.save(initial))

            val threads = 8
            val rounds = 40
            val pool = Executors.newFixedThreadPool(threads)
            val start = CountDownLatch(1)
            try {
                val tasks = (0 until threads).map { worker ->
                    Callable {
                        start.await(5, TimeUnit.SECONDS)
                        repeat(rounds) { round ->
                            if (worker < 4) {
                                val target = "dev-$worker"
                                val tag = "r-$round"
                                store.mutate { current ->
                                    current.map { pc ->
                                        if (pc.device == target) {
                                            pc.copy(
                                                tags = listOf(tag),
                                                relay = RelayRecord(
                                                    route = "route-$worker-$round",
                                                    identity = "id-$worker",
                                                    relays = listOf("https://sfo3.relay.sheprd.org"),
                                                ),
                                            )
                                        } else pc
                                    } to Unit
                                }
                            } else {
                                val loaded = store.load()
                                assertEquals(
                                    "Concurrent reader must never observe empty or truncated list",
                                    4,
                                    loaded.size,
                                )
                            }
                        }
                    }
                }
                val futures = tasks.map { pool.submit(it) }
                start.countDown()
                futures.forEach { it.get(30, TimeUnit.SECONDS) }
            } finally {
                pool.shutdownNow()
            }

            val finalList = ComputersStore(file).load()
            assertEquals(4, finalList.size)
            for (i in 0 until 4) {
                val pc = finalList.first { it.device == "dev-$i" }
                assertEquals(listOf("r-${rounds - 1}"), pc.tags)
                assertEquals("route-$i-${rounds - 1}", pc.relay?.route)
            }
        } finally {
            dir.deleteRecursively()
        }
    }
}
