"""Run: python3 -m unittest discover -s scripts/release/tests -v"""
import importlib.util
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest import mock
import urllib.error


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


SCRIPTS = Path(__file__).resolve().parents[1]
MSSTORE = load("msstore", SCRIPTS / "msstore.py")
VERSION = "20261216.1"
X64 = "a" * 64
ARM64 = "b" * 64
RELEASE = f"https://github.com/sheprd-labs/sheprd/releases/download/v{VERSION}"
ENV = {
    "MSSTORE_TENANT_ID": "11111111-2222-3333-4444-555555555555",
    "MSSTORE_CLIENT_ID": "66666666-7777-8888-9999-aaaaaaaaaaaa",
    "MSSTORE_CLIENT_SECRET": "super-secret-value",
    "MSSTORE_SELLER_ID": "12345678",
    "MSSTORE_PRODUCT_ID": "9NBLGGH4N123",
}


class FakeResponse:
    def __init__(self, payload):
        self.payload = json.dumps(payload).encode("utf-8")

    def read(self):
        return self.payload

    def __enter__(self):
        return self

    def __exit__(self, *_):
        return False


class MsstoreTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="sheprd-msstore-test-")
        self.addCleanup(temp.cleanup)
        self.work = Path(temp.name)
        self.sums = self.work / "SHA256SUMS"
        self.write_sums(arm64=True)

    def write_sums(self, arm64):
        lines = [
            f"{'c' * 64}  Sheprd-{VERSION}-x86_64-pc-windows-msvc.zip",
            f"{X64}  Sheprd-{VERSION}-x86_64-pc-windows-msvc-setup.exe",
        ]
        if arm64:
            lines.append(f"{ARM64}  Sheprd-{VERSION}-aarch64-pc-windows-msvc-setup.exe")
        self.sums.write_text("\n".join(lines) + "\n", encoding="utf-8")

    def test_payload_matches_published_checksums(self):
        payload = MSSTORE.build_payload(VERSION, self.sums)
        self.assertEqual(payload, {
            "packages": [
                {
                    "packageUrl": f"{RELEASE}/Sheprd-{VERSION}-x86_64-pc-windows-msvc-setup.exe",
                    "languages": ["en-us"],
                    "architectures": ["X64"],
                    "isSilentInstall": True,
                    "installerParameters": "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART",
                    "packageType": "exe",
                },
                {
                    "packageUrl": f"{RELEASE}/Sheprd-{VERSION}-aarch64-pc-windows-msvc-setup.exe",
                    "languages": ["en-us"],
                    "architectures": ["Arm64"],
                    "isSilentInstall": True,
                    "installerParameters": "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART",
                    "packageType": "exe",
                },
            ]
        })
        self.write_sums(arm64=False)
        x64_only = MSSTORE.build_payload(VERSION, self.sums)
        self.assertEqual([p["architectures"] for p in x64_only["packages"]], [["X64"]])
        self.sums.write_text(f"{ARM64}  Sheprd-{VERSION}-aarch64-pc-windows-msvc-setup.exe\n", encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "x86_64"):
            MSSTORE.build_payload(VERSION, self.sums)
        with self.assertRaises(ValueError):
            MSSTORE.build_payload("v" + VERSION, self.sums)

    def test_check_payload_rejects_mismatched_packages(self):
        base = MSSTORE.build_payload(VERSION, self.sums)
        cases = [
            ("not exe", lambda p: p["packages"][0].update(packageType="msi")),
            ("not silent", lambda p: p["packages"][0].update(isSilentInstall=False)),
            ("wrong switches", lambda p: p["packages"][0].update(installerParameters="/S")),
            ("wrong url", lambda p: p["packages"][0].update(packageUrl="https://example.com/evil.exe")),
            ("duplicate arch", lambda p: p["packages"][1].update(architectures=["X64"])),
            ("missing arm64", lambda p: p["packages"].pop()),
        ]
        for name, mutate in cases:
            candidate = json.loads(json.dumps(base))
            mutate(candidate)
            with self.subTest(name), self.assertRaises(ValueError):
                MSSTORE.check_payload(VERSION, self.sums, candidate)

    def test_installer_script_remains_per_user(self):
        iss = (SCRIPTS / "sheprd.iss").read_text(encoding="utf-8")
        self.assertIn("\nPrivilegesRequired=lowest\n", iss)

    def test_submit_without_credentials_warns_and_makes_no_requests(self):
        with mock.patch.dict(MSSTORE.os.environ, {}, clear=True), \
                mock.patch.object(MSSTORE.urllib.request, "urlopen") as urlopen, \
                mock.patch("builtins.print") as printed:
            result = MSSTORE.submit(VERSION, self.sums)
        self.assertIsNone(result)
        urlopen.assert_not_called()
        self.assertIn("::warning::Microsoft Store credentials not configured", printed.call_args.args[0])

    def test_load_config_validates_identifiers(self):
        for key, bad in (
            ("MSSTORE_TENANT_ID", "not-a-uuid"),
            ("MSSTORE_CLIENT_ID", "../escape"),
            ("MSSTORE_SELLER_ID", "abc"),
            ("MSSTORE_PRODUCT_ID", "9NBL/../../bad"),
        ):
            with self.subTest(key=key), mock.patch.dict(MSSTORE.os.environ, {**ENV, key: bad}, clear=True):
                with self.assertRaisesRegex(ValueError, key):
                    MSSTORE.load_config()

    def test_submit_updates_commits_polls_and_submits(self):
        calls = []
        responses = iter([
            {"access_token": "tok-123"},
            {"isSuccess": True, "responseData": {"isReady": True, "ongoingSubmissionId": ""}},
            {"isSuccess": True, "responseData": {"pollingUrl": "/submission/v1/product/9NBLGGH4N123/status"}},
            {"isSuccess": True, "responseData": {"pollingUrl": "/submission/v1/product/9NBLGGH4N123/status"}},
            {"isSuccess": True, "responseData": {"isReady": False, "ongoingSubmissionId": ""}},
            {"IsSuccess": True, "ResponseData": {"IsReady": True, "OngoingSubmissionId": ""}},
            {"isSuccess": True, "responseData": {"submissionId": "sub-999"}},
        ])

        def fake_urlopen(request, timeout=0):
            body = request.data.decode("utf-8") if request.data else None
            calls.append((request.get_method(), request.full_url, dict(request.header_items()), body))
            return FakeResponse(next(responses))

        with mock.patch.dict(MSSTORE.os.environ, ENV, clear=True), \
                mock.patch.object(MSSTORE.urllib.request, "urlopen", side_effect=fake_urlopen), \
                mock.patch.object(MSSTORE.time, "sleep") as sleep, \
                mock.patch("builtins.print") as printed:
            submission_id = MSSTORE.submit(VERSION, self.sums, poll_interval=1, poll_timeout=60)

        self.assertEqual(submission_id, "sub-999")
        sleep.assert_called_once_with(1)
        self.assertIn("sub-999", printed.call_args.args[0])
        self.assertEqual([(method, url) for method, url, _, _ in calls], [
            ("POST", f"https://login.microsoftonline.com/{ENV['MSSTORE_TENANT_ID']}/oauth2/v2.0/token"),
            ("GET", f"https://api.store.microsoft.com/submission/v1/product/{ENV['MSSTORE_PRODUCT_ID']}/status"),
            ("PUT", f"https://api.store.microsoft.com/submission/v1/product/{ENV['MSSTORE_PRODUCT_ID']}/packages"),
            ("POST", f"https://api.store.microsoft.com/submission/v1/product/{ENV['MSSTORE_PRODUCT_ID']}/packages/commit"),
            ("GET", f"https://api.store.microsoft.com/submission/v1/product/{ENV['MSSTORE_PRODUCT_ID']}/status"),
            ("GET", f"https://api.store.microsoft.com/submission/v1/product/{ENV['MSSTORE_PRODUCT_ID']}/status"),
            ("POST", f"https://api.store.microsoft.com/submission/v1/product/{ENV['MSSTORE_PRODUCT_ID']}/submit"),
        ])
        for _, _, headers, _ in calls[1:]:
            self.assertEqual(headers["Authorization"], "Bearer tok-123")
            self.assertEqual(headers["X-seller-account-id"], ENV["MSSTORE_SELLER_ID"])
        put_payload = json.loads(calls[2][3])
        self.assertEqual(put_payload, MSSTORE.build_payload(VERSION, self.sums))

    def test_submit_stops_when_an_ongoing_submission_exists(self):
        responses = iter([
            {"access_token": "tok-123"},
            {"isSuccess": True, "responseData": {"isReady": True, "ongoingSubmissionId": "sub-in-flight"}},
        ])
        with mock.patch.dict(MSSTORE.os.environ, ENV, clear=True), \
                mock.patch.object(MSSTORE.urllib.request, "urlopen", side_effect=lambda *_, **__: FakeResponse(next(responses))):
            with self.assertRaisesRegex(ValueError, "ongoing submission: sub-in-flight"):
                MSSTORE.submit(VERSION, self.sums)

    def test_token_error_does_not_leak_client_secret(self):
        error = urllib.error.HTTPError(
            "https://login.microsoftonline.com/x/oauth2/v2.0/token",
            401,
            "Unauthorized",
            {},
            io.BytesIO(b'{"error":"invalid_client","error_description":"bad secret"}'),
        )
        with mock.patch.dict(MSSTORE.os.environ, ENV, clear=True), \
                mock.patch.object(MSSTORE.urllib.request, "urlopen", side_effect=error):
            with self.assertRaises(ValueError) as raised:
                MSSTORE.submit(VERSION, self.sums)
        self.assertNotIn(ENV["MSSTORE_CLIENT_SECRET"], str(raised.exception))
        self.assertIn("HTTP 401", str(raised.exception))


if __name__ == "__main__":
    unittest.main()
