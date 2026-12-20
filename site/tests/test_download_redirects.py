"""Offline tests for website/tools/download_redirects.py."""

from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "website/tools"))
import download_redirects


def sample_release(version="20261219.1", **overrides):
    release = {
        "tag_name": f"v{version}",
        "draft": False,
        "prerelease": False,
        "assets": [
            {
                "name": template.format(version=version),
                "browser_download_url": download_redirects.expected_url(version, template),
            }
            for template in download_redirects.ROUTES.values()
        ],
    }
    release.update(overrides)
    return release


class DownloadRedirectsTests(unittest.TestCase):
    def test_resolves_all_desktop_installers_from_latest_stable_release(self):
        version, targets = download_redirects.resolve_release_targets(sample_release("20261219.2"))
        self.assertEqual(version, "20261219.2")
        self.assertEqual(
            targets,
            {
                "macos": "https://github.com/sheprd-labs/sheprd/releases/download/v20261219.2/Sheprd-20261219.2-universal-apple-darwin.dmg",
                "windows": "https://github.com/sheprd-labs/sheprd/releases/download/v20261219.2/Sheprd-20261219.2-x86_64-pc-windows-msvc-setup.exe",
                "windows-arm64": "https://github.com/sheprd-labs/sheprd/releases/download/v20261219.2/Sheprd-20261219.2-aarch64-pc-windows-msvc-setup.exe",
            },
        )
        rendered = download_redirects.render_redirects(targets, version=version)
        for slug, url in targets.items():
            self.assertIn(f"/download/{slug} {url} 302!\n", rendered)
            self.assertIn(f"/download/{slug}/ {url} 302!\n", rendered)

    def test_rejects_draft_prerelease_bad_tag_or_tampered_url(self):
        with self.assertRaises(ValueError):
            download_redirects.resolve_release_targets(sample_release(draft=True))
        with self.assertRaises(ValueError):
            download_redirects.resolve_release_targets(sample_release(prerelease=True))
        with self.assertRaises(ValueError):
            download_redirects.resolve_release_targets(sample_release(tag_name="v0.1.0"))

        missing = sample_release()
        missing["assets"].pop()
        with self.assertRaises(ValueError):
            download_redirects.resolve_release_targets(missing)

        tampered = sample_release()
        tampered["assets"][0]["browser_download_url"] = "https://evil.example/Sheprd.dmg"
        with self.assertRaises(ValueError):
            download_redirects.resolve_release_targets(tampered)

    def test_preserve_keeps_consistent_live_targets_and_falls_back_otherwise(self):
        live = {
            slug: download_redirects.expected_url("20261218.1", template)
            for slug, template in download_redirects.ROUTES.items()
        }
        version, targets = download_redirects.preserve_or_fallback(live.get)
        self.assertEqual(version, "20261218.1")
        self.assertEqual(targets, live)

        mixed = dict(live)
        mixed["windows"] = download_redirects.expected_url("20261217.1", download_redirects.ROUTES["windows"])
        version, targets = download_redirects.preserve_or_fallback(mixed.get)
        self.assertIsNone(version)
        self.assertTrue(all(url == download_redirects.RELEASES_LATEST for url in targets.values()))

        bad = dict(live)
        bad["macos"] = "https://evil.example/file.dmg"
        version, targets = download_redirects.preserve_or_fallback(bad.get)
        self.assertIsNone(version)
        self.assertTrue(all(url == download_redirects.RELEASES_LATEST for url in targets.values()))

    def test_cli_fallback_writes_redirects_atomically(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp) / "_redirects"
            download_redirects.main(["--fallback", str(out)])
            text = out.read_text(encoding="utf-8")
            self.assertIn(f"/download/macos {download_redirects.RELEASES_LATEST} 302!\n", text)
            self.assertIn(f"/download/windows {download_redirects.RELEASES_LATEST} 302!\n", text)
            self.assertIn(f"/download/windows-arm64 {download_redirects.RELEASES_LATEST} 302!\n", text)


if __name__ == "__main__":
    unittest.main()
