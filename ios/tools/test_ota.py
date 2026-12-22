#!/usr/bin/env python3
"""Tests ota.sh headless and interactive signing paths with stand-ins for
xcodegen, xcodebuild, security, and sheprd so they need no Xcode, keychain,
certificate, or Apple account. Copies ota.sh and signing.sh into a temporary
directory so running the tests never touches the checkout's ios/build/ota."""

import base64
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
SHEBANG = f"#!{sys.executable}\n"

XCODEGEN = SHEBANG + """import json, os, sys
with open(os.path.join(os.environ["STUB_STATE"], "calls"), "a") as calls:
    calls.write(json.dumps(["xcodegen", *sys.argv[1:]]) + "\\n")
"""

XCODEBUILD = SHEBANG + """import json, os, sys
from pathlib import Path

state = Path(os.environ["STUB_STATE"])
args = sys.argv[1:]
mode = "export" if "-exportArchive" in args else "archive"
with open(state / "calls", "a") as calls:
    calls.write(json.dumps(["xcodebuild", mode, *args]) + "\\n")

if "-authenticationKeyPath" in args:
    key_path = Path(args[args.index("-authenticationKeyPath") + 1])
    if not key_path.is_file():
        sys.exit(f"missing auth key: {key_path}")

if mode == "archive":
    target = Path(args[args.index("-archivePath") + 1])
    target.mkdir(parents=True, exist_ok=True)
    (target / "Info.plist").write_text("archive")
else:
    target = Path(args[args.index("-exportPath") + 1])
    target.mkdir(parents=True, exist_ok=True)
    (target / "SheprdRemote.ipa").write_text("ipa")
"""

SECURITY = SHEBANG + """import json, os, sys
state = os.environ["STUB_STATE"]
args = sys.argv[1:]
with open(os.path.join(state, "calls"), "a") as calls:
    calls.write(json.dumps(["security", *args]) + "\\n")
search = os.path.join(state, "search")
command = args[0]
if command == "list-keychains":
    if "-s" in args:
        with open(search, "w") as out:
            out.write("".join(path + "\\n" for path in args[args.index("-s") + 1:]))
    else:
        with open(search) as listed:
            for path in listed.read().splitlines():
                print(f'    "{path}"')
elif command == "find-identity":
    print('  1) ABCDEF "Apple Development: Someone (TEAM)"')
    print("     1 valid identities found")
"""

SHEPRD = SHEBANG + """import json, os, sys
with open(os.path.join(os.environ["STUB_STATE"], "calls"), "a") as calls:
    calls.write(json.dumps(["sheprd", *sys.argv[1:]]) + "\\n")
print("sheprd://file/test")
"""

ORIGINAL = ["/Users/someone/Library/Keychains/login.keychain-db"]


class OtaScriptTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        root = Path(self.temp.name).resolve()
        self.repo = root / "repo"
        self.ios_dir = self.repo / "ios"
        self.tools_dir = self.ios_dir / "tools"
        self.home = root / "home"
        self.state = root / "state"
        self.stubs = root / "bin"
        for directory in (self.tools_dir, self.home, self.state, self.stubs):
            directory.mkdir(parents=True)
        for script_name in ("ota.sh", "signing.sh"):
            shutil.copy2(HERE / script_name, self.tools_dir / script_name)
        (self.state / "search").write_text("".join(path + "\n" for path in ORIGINAL))
        for name, script in (
            ("xcodegen", XCODEGEN),
            ("xcodebuild", XCODEBUILD),
            ("security", SECURITY),
            ("sheprd", SHEPRD),
        ):
            path = self.stubs / name
            path.write_text(script)
            path.chmod(0o755)
        self.env = {
            "HOME": str(self.home),
            "PATH": f"{self.stubs}:/usr/bin:/bin",
            "STUB_STATE": str(self.state),
            "XCODEGEN": str(self.stubs / "xcodegen"),
            "XCODEBUILD": str(self.stubs / "xcodebuild"),
            "SHEPRD": str(self.stubs / "sheprd"),
            "BUILD_NUMBER": "202612091730",
        }

    def run_ota(self, cwd=None, **extra_env):
        env = {**self.env, **extra_env}
        env = {key: value for key, value in env.items() if value is not None}
        return subprocess.run(
            ["/bin/sh", str(self.tools_dir / "ota.sh")],
            cwd=cwd or self.repo,
            env=env,
            capture_output=True,
            text=True,
        )

    def calls(self):
        path = self.state / "calls"
        if not path.exists():
            return []
        return [json.loads(line) for line in path.read_text().splitlines()]

    def search(self):
        return (self.state / "search").read_text().splitlines()

    def test_interactive_default_uses_login_keychain_and_no_auth_key(self):
        result = self.run_ota()
        self.assertEqual(result.returncode, 0, result.stderr)
        security_calls = [c for c in self.calls() if c[0] == "security"]
        self.assertEqual(security_calls, [])
        xcode_calls = [c for c in self.calls() if c[0] == "xcodebuild"]
        self.assertEqual(len(xcode_calls), 2)
        self.assertIn("SHEPRD_APP_INSTALL=APP_INSTALL", xcode_calls[0])
        for call in xcode_calls:
            self.assertIn("-allowProvisioningUpdates", call)
            self.assertNotIn("-authenticationKeyPath", call)
        sheprd_calls = [c for c in self.calls() if c[0] == "sheprd"]
        self.assertEqual(sheprd_calls, [["sheprd", "phone", "share", "build/ota/Sheprd-202612091730.ipa"]])
        self.assertTrue((self.ios_dir / "build" / "ota" / "Sheprd-202612091730.ipa").is_file())

    def test_headless_signing_dir_sets_up_keychain_and_asc_auth(self):
        signing_dir = self.home / ".config" / "sheprd" / "ios-ota"
        signing_dir.mkdir(parents=True)
        (signing_dir / "signing.p12").write_bytes(b"p12-bytes")
        (signing_dir / "signing.passphrase").write_text("p12-pass\n")
        (signing_dir / "auth-key.p8").write_text("-----BEGIN PRIVATE KEY-----\ndummy\n-----END PRIVATE KEY-----\n")
        (signing_dir / "asc-key-id").write_text("KEY123\n")
        (signing_dir / "asc-issuer-id").write_text("ISSUER123\n")

        result = self.run_ota()
        self.assertEqual(result.returncode, 0, result.stderr)

        import_calls = [c for c in self.calls() if c[:2] == ["security", "import"]]
        self.assertEqual(len(import_calls), 1)
        self.assertEqual(import_calls[0][2], str(signing_dir / "signing.p12"))
        self.assertEqual(self.search(), ORIGINAL)
        self.assertTrue((signing_dir / "signing.p12").exists())

        xcode_calls = [c for c in self.calls() if c[0] == "xcodebuild"]
        self.assertEqual(len(xcode_calls), 2)
        for call in xcode_calls:
            self.assertIn("-allowProvisioningUpdates", call)
            self.assertEqual(call[call.index("-authenticationKeyPath") + 1], str(signing_dir / "auth-key.p8"))
            self.assertEqual(call[call.index("-authenticationKeyID") + 1], "KEY123")
            self.assertEqual(call[call.index("-authenticationKeyIssuerID") + 1], "ISSUER123")

    def test_relative_signing_paths_resolve_from_caller_working_directory(self):
        creds = self.repo / "credentials"
        creds.mkdir()
        (creds / "signing.p12").write_bytes(b"p12-bytes")
        (creds / "signing.passphrase").write_text("p12-pass\n")
        (creds / "auth-key.p8").write_text("-----BEGIN PRIVATE KEY-----\ndummy\n-----END PRIVATE KEY-----\n")
        (creds / "asc-key-id").write_text("RELKEY\n")
        (creds / "asc-issuer-id").write_text("RELISSUER\n")

        result = self.run_ota(cwd=self.repo, IOS_OTA_SIGNING_DIR="credentials")
        self.assertEqual(result.returncode, 0, result.stderr)

        import_calls = [c for c in self.calls() if c[:2] == ["security", "import"]]
        self.assertEqual(len(import_calls), 1)
        self.assertEqual(import_calls[0][2], str(creds / "signing.p12"))

        xcode_calls = [c for c in self.calls() if c[0] == "xcodebuild"]
        self.assertEqual(len(xcode_calls), 2)
        for call in xcode_calls:
            self.assertEqual(call[call.index("-authenticationKeyPath") + 1], str(creds / "auth-key.p8"))

    def test_relative_p12_and_asc_key_env_paths_resolve_from_caller_cwd(self):
        creds = self.repo / "env-creds"
        creds.mkdir()
        (creds / "dev.p12").write_bytes(b"p12-bytes")
        (creds / "key.p8").write_text("-----BEGIN PRIVATE KEY-----\ndummy\n-----END PRIVATE KEY-----\n")

        result = self.run_ota(
            cwd=self.repo,
            IOS_SIGNING_P12_PATH="env-creds/dev.p12",
            IOS_SIGNING_P12_PASSWORD="secret",
            ASC_KEY_PATH="env-creds/key.p8",
            ASC_KEY_ID="ENVKEY",
            ASC_ISSUER_ID="ENVISSUER",
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        import_calls = [c for c in self.calls() if c[:2] == ["security", "import"]]
        self.assertEqual(import_calls[0][2], str(creds / "dev.p12"))
        xcode_calls = [c for c in self.calls() if c[0] == "xcodebuild"]
        self.assertEqual(xcode_calls[0][xcode_calls[0].index("-authenticationKeyPath") + 1], str(creds / "key.p8"))

    def test_env_p12_base64_and_asc_key_p8_cleans_up_temp_files(self):
        result = self.run_ota(
            IOS_SIGNING_P12_BASE64=base64.b64encode(b"p12-bytes").decode(),
            IOS_SIGNING_P12_PASSWORD="secret",
            ASC_KEY_P8="-----BEGIN PRIVATE KEY-----\ndummy\n-----END PRIVATE KEY-----",
            ASC_KEY_ID="ENVKEY",
            ASC_ISSUER_ID="ENVISSUER",
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        xcode_calls = [c for c in self.calls() if c[0] == "xcodebuild"]
        self.assertEqual(len(xcode_calls), 2)
        key_path = Path(xcode_calls[0][xcode_calls[0].index("-authenticationKeyPath") + 1])
        self.assertFalse(key_path.exists())
        self.assertEqual(self.search(), ORIGINAL)

    def test_explicit_missing_signing_dir_fails(self):
        result = self.run_ota(IOS_OTA_SIGNING_DIR=str(self.home / "nope"))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("IOS_OTA_SIGNING_DIR does not exist", result.stderr)
        self.assertEqual(self.calls(), [])

    def test_partial_asc_config_fails(self):
        signing_dir = self.home / ".config" / "sheprd" / "ios-ota"
        signing_dir.mkdir(parents=True)
        (signing_dir / "auth-key.p8").write_text("dummy")
        (signing_dir / "asc-key-id").write_text("KEY123\n")
        result = self.run_ota()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("ASC_KEY_ID and ASC_ISSUER_ID", result.stderr)
        self.assertEqual(self.calls(), [])


if __name__ == "__main__":
    os.chdir(HERE)
    unittest.main()
