"""Offline coverage for Gradle's plain-console dependency failures."""

from contextlib import nullcontext
import io
import os
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
import tomllib
import unittest
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
from gradle_ci import cache_snapshot, relay, retry_delay, run

HEADER = b"* What went wrong:\n"
DOWNLOAD = (
    b"   > Could not GET 'https://repo.maven.apache.org/maven2/org/example.pom'. "
    b"Received status code 429 from server: Too Many Requests\n"
)


class GradleRetryTests(unittest.TestCase):
    def limited(self, log):
        output = io.BytesIO()
        limited = relay(io.BytesIO(log), output)
        self.assertEqual(output.getvalue(), log)
        return limited

    def test_rate_limited_download_keeps_the_whole_log(self):
        for method in (b"GET", b"HEAD"):
            error = DOWNLOAD.replace(b"GET", method)
            log = HEADER + error + error + b"* Try:\nBUILD FAILED\n"
            self.assertEqual(self.limited(log), {"Maven Central"})

    def test_only_known_repository_names_reach_the_summary(self):
        mirror = DOWNLOAD.replace(b"repo.maven.apache.org", b"maven-central.storage-download.googleapis.com")
        other = DOWNLOAD.replace(b"repo.maven.apache.org", b"unlisted.example")
        self.assertEqual(self.limited(HEADER + mirror + other), {"Google Central mirror", "other repository"})

    def test_unrelated_failures_and_task_output_do_not_retry(self):
        self.assertFalse(self.limited(DOWNLOAD + HEADER + b"Test 429 failed\n* Try:\n" + DOWNLOAD))
        self.assertFalse(self.limited(HEADER + DOWNLOAD.replace(b"429", b"403")))
        self.assertFalse(self.limited(HEADER + DOWNLOAD.replace(b"GET", b"POST")))

    def test_backoff_is_bounded_and_stops_on_success_or_another_failure(self):
        self.assertEqual([retry_delay(1, True, i) for i in range(3)], [30, 60, None])
        for status in (0, 2, -15, 130):
            self.assertIsNone(retry_delay(status, True, 1))
        self.assertIsNone(retry_delay(1, False, 1))


class GradleReportingTests(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.home = Path(temp.name)
        self.summary = self.home / "summary.md"

    def test_cache_probe_requires_jars_at_the_pinned_versions(self):
        catalog = Path(__file__).resolve().parents[1] / "gradle/libs.versions.toml"
        versions = tomllib.loads(catalog.read_text())["versions"]
        files = self.home / "caches/modules-2/files-2.1"
        kotlin = files / "org.jetbrains.kotlin/kotlin-gradle-plugin" / versions["kotlin"] / "hash"
        sdk = files / "org.robolectric/android-all-instrumented"
        kotlin.mkdir(parents=True)
        (kotlin / "plugin.pom").touch()
        (sdk / "old/hash").mkdir(parents=True)
        (sdk / "old/hash/sdk.jar").touch()
        self.assertEqual(cache_snapshot(self.home, True), "Kotlin plugin missing, Robolectric SDK missing")
        (kotlin / "plugin.jar").touch()
        current = sdk / versions["robolectricSdk35"] / "hash"
        current.mkdir(parents=True)
        (current / "sdk.jar").touch()
        self.assertEqual(cache_snapshot(self.home, True), "Kotlin plugin present, Robolectric SDK present")
        self.assertEqual(cache_snapshot(self.home, False), "Kotlin plugin present")

    def build(self, attempts):
        env = {"GRADLE_USER_HOME": str(self.home), "GITHUB_STEP_SUMMARY": str(self.summary)}
        output = io.TextIOWrapper(io.BytesIO(), write_through=True)
        with (
            patch.dict(os.environ, env),
            patch("sys.stdout", output),
            patch("gradle_ci.time.sleep") as sleep,
            patch("gradle_ci.subprocess.Popen") as popen,
        ):
            popen.side_effect = [
                nullcontext(Mock(stdout=io.BytesIO(log), wait=Mock(return_value=status)))
                for status, log in attempts
            ]
            self.assertEqual(run(["--max-workers=2", "test"]), attempts[-1][0])
            self.assertEqual(sleep.call_count, len(attempts) - 1)
        return output.buffer.getvalue().decode(), self.summary.read_text()

    def test_recovered_limit_still_warns_once(self):
        log, summary = self.build([(1, HEADER + DOWNLOAD * 2), (0, b"BUILD SUCCESSFUL\n")])
        self.assertEqual(log.count("::warning"), 1)
        self.assertIn("Gradle test passed. HTTP 429: Maven Central. Retries: 1.", summary)
        self.assertIn("Robolectric SDK missing", summary)
        self.assertNotIn("example.pom", summary)

    def test_exhausted_limit_preserves_failure(self):
        log, summary = self.build([(1, HEADER + DOWNLOAD)] * 3)
        self.assertEqual(log.count("::warning"), 1)
        self.assertIn("Gradle test failed. HTTP 429: Maven Central. Retries: 2.", summary)

    def test_unavailable_cache_does_not_block_gradle(self):
        with patch("gradle_ci.cache_snapshot", side_effect=OSError):
            _, summary = self.build([(0, b"BUILD SUCCESSFUL\n")])
        self.assertIn("Cache before build: unavailable", summary)

    def test_clean_build_has_no_warning(self):
        log, summary = self.build([(0, b"BUILD SUCCESSFUL\n")])
        self.assertNotIn("::warning", log)
        self.assertIn("HTTP 429: none. Retries: 0.", summary)


if __name__ == "__main__":
    unittest.main()
