package org.sheprd.model

/**
 * How the app names the computer [device]: its name, with the start of its
 * fingerprint when another paired computer has the same name, as on iOS.
 * Null when no paired computer is [device].
 */
fun List<Computer>.displayName(forDevice: String): String? =
    firstOrNull { it.device == forDevice }?.let(::displayName)

/** [computer]'s name, told apart from same-named computers by its fingerprint. */
fun List<Computer>.displayName(computer: Computer): String =
    if (count { it.name == computer.name } > 1) "${computer.name} (${computer.fingerprint.hex.take(8)})" else computer.name
