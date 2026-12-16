"""Run Gradle in Android CI, backing off only for rate-limited downloads."""

import os
from pathlib import Path
import re
import subprocess
import sys
import time
import tomllib
from collections.abc import Iterable
from typing import BinaryIO

# Keep the three attempts within the job budget even when Gradle spends
# several minutes trying multiple artifacts before reporting the failure.
BACKOFF_SECONDS = (30, 60)
RATE_LIMIT = re.compile(
    rb"Could not (?:GET|HEAD) 'https?://([^/']+)(?:/[^']*)?'\. Received status code 429 from server\b"
)
REPOSITORIES = {
    b"repo.maven.apache.org": "Maven Central",
    b"repo1.maven.org": "Maven Central",
    b"maven-central.storage-download.googleapis.com": "Google Central mirror",
    b"dl.google.com": "Google Maven",
    b"plugins.gradle.org": "Gradle Plugin Portal",
}


def relay(lines: Iterable[bytes], output: BinaryIO) -> set[str]:
    """Stream the full log and look for download errors in Gradle's failure report."""
    in_failure = False
    limited = set()
    for line in lines:
        output.write(line)
        output.flush()
        if line.startswith(b"* "):
            in_failure = line.strip() == b"* What went wrong:"
        elif in_failure and (match := RATE_LIMIT.search(line)):
            # Never copy arbitrary download URLs into annotations or Markdown.
            limited.add(REPOSITORIES.get(match[1], "other repository"))
    return limited


def retry_delay(status: int, limited: bool, attempt: int) -> int | None:
    if status == 1 and limited and attempt < len(BACKOFF_SECONDS):
        return BACKOFF_SECONDS[attempt]
    return None


def cache_snapshot(home: Path, tests: bool) -> str:
    """Probe artifacts, not build-cache hits, before Gradle can populate the cache."""
    with (Path(__file__).resolve().parents[1] / "gradle/libs.versions.toml").open("rb") as catalog:
        versions = tomllib.load(catalog)["versions"]
    files = home / "caches/modules-2/files-2.1"
    probes = {"Kotlin plugin": f"org.jetbrains.kotlin/kotlin-gradle-plugin/{versions['kotlin']}"}
    if tests:
        probes["Robolectric SDK"] = f"org.robolectric/android-all-instrumented/{versions['robolectricSdk35']}"
    states = []
    for name, path in probes.items():
        present = any(jar.is_file() for jar in (files / path).glob("*/*.jar"))
        states.append(f"{name} {'present' if present else 'missing'}")
    return ", ".join(states)


def report(task: str, cache: str, limited: set[str], retries: int, status: int) -> None:
    outcome = "passed" if status == 0 else "failed"
    message = f"Gradle {task} {outcome}. HTTP 429: {', '.join(sorted(limited)) or 'none'}. Retries: {retries}."
    if limited:
        print(f"::warning title=Gradle download rate limit::{message}", flush=True)
    if summary := os.environ.get("GITHUB_STEP_SUMMARY"):
        try:
            with open(summary, "a", encoding="utf-8") as output:
                print(f"- {message} Cache before build: {cache}.", file=output)
        except OSError:
            print("Could not write Gradle job summary.", file=sys.stderr)


def run(args: list[str]) -> int:
    task = next((arg for arg in args if re.fullmatch(r"[a-zA-Z0-9:]+", arg)), "build")
    home = Path(os.environ.get("GRADLE_USER_HOME", Path.home() / ".gradle"))
    try:
        cache = cache_snapshot(home, "test" in args)
    except (OSError, KeyError, tomllib.TOMLDecodeError):
        # A catalog change or unreadable cache must not prevent Gradle from running.
        cache = "unavailable"
    print(f"Gradle cache before build: {cache}.", flush=True)
    repositories = set()
    attempt = 0
    while True:
        with subprocess.Popen(
            ["./gradlew", *args], stdout=subprocess.PIPE, stderr=subprocess.STDOUT
        ) as process:
            assert process.stdout is not None
            limited = relay(process.stdout, sys.stdout.buffer)
            status = process.wait()
        repositories.update(limited)
        delay = retry_delay(status, bool(limited), attempt)
        if delay is None:
            report(task, cache, repositories, attempt, status)
            return status if status >= 0 else 128 - status
        attempt += 1
        print(
            f"Gradle download hit HTTP 429. Retrying in {delay}s "
            f"(attempt {attempt + 1} of {len(BACKOFF_SECONDS) + 1}).",
            flush=True,
        )
        time.sleep(delay)


if __name__ == "__main__":
    sys.exit(run(sys.argv[1:]))
