"""Contract and packaging tests for the standalone SheprdVMMenuBar.app workflow."""

from pathlib import Path
import platform
import re
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[3]
WORKFLOW = (ROOT / ".github/workflows/vm-menubar.yml").read_text()
SECTIONS = re.split(r"^  ([a-z-]+):\n", WORKFLOW.split("\njobs:\n", 1)[1], flags=re.M)
JOBS = dict(zip(SECTIONS[1::2], SECTIONS[2::2]))


class VmMenuBarWorkflowTests(unittest.TestCase):
    def test_workflow_enforces_privilege_and_release_boundaries(self):
        self.assertIn("\npermissions: {}\n", WORKFLOW)
        self.assertEqual(list(JOBS), ["build", "publish"])

        build = JOBS["build"]
        self.assertIn("github.event.pull_request.draft != true", build)
        self.assertNotIn("secrets.", build)
        self.assertNotIn("environment:", build)
        self.assertIn("persist-credentials: false", build)
        self.assertIn("save-if: ${{ github.ref == 'refs/heads/main' }}", build)
        self.assertIn("scripts/release/package-vm-menubar.sh --ad-hoc-sign", build)

        publish = JOBS["publish"]
        self.assertIn("    needs: build\n", publish)
        self.assertIn("    environment: release\n", publish)
        self.assertIn("github.repository == 'sheprd-labs/sheprd'", publish)
        self.assertIn("github.ref == 'refs/heads/main'", publish)
        self.assertIn("github.actor == 'penso'", publish)
        self.assertIn("github.triggering_actor == 'penso'", publish)
        self.assertIn("persist-credentials: false", publish)
        self.assertIn("scripts/release/package-vm-menubar.sh", publish)
        self.assertIn("scripts/release/sign-vm-menubar.sh", publish)
        self.assertIn("actions/attest-build-provenance@", publish)
        # Never steal /releases/latest from the main Sheprd desktop release.
        self.assertIn("--latest=false", publish)
        self.assertIn('tag="vm-menubar-v${VERSION}"', publish)
        # The signing job must never execute downloaded binaries.
        self.assertNotIn("--version", publish)
        self.assertNotIn("--help", publish)

    def test_all_actions_are_sha_pinned(self):
        uses = re.findall(r"uses:\s+([^\s#]+)", WORKFLOW)
        self.assertGreaterEqual(len(uses), 5)
        for ref in uses:
            with self.subTest(action=ref):
                self.assertRegex(ref, r"^[^@]+@[0-9a-f]{40}$")

    @unittest.skipUnless(platform.system() == "Darwin" and platform.machine() == "arm64", "Apple Silicon macOS only")
    def test_package_script_builds_and_verifies_standalone_bundle(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bins = root / "bins"
            out = root / "out"
            bins.mkdir()
            out.mkdir()
            stub_c = root / "stub.c"
            stub_c.write_text("int main(void) { return 0; }\n")
            stub_bin = root / "stub"
            subprocess.run(["cc", "-arch", "arm64", str(stub_c), "-o", str(stub_bin)], check=True)
            for name in ("sheprd-vm-menubar", "sheprd-machine-broker", "sheprd-vm"):
                dest = bins / name
                dest.write_bytes(stub_bin.read_bytes())
                dest.chmod(0o755)
            disk = bins / "MachineAgent.img"
            disk.write_bytes(b"disk")
            result = subprocess.run(
                [
                    "bash",
                    str(ROOT / "scripts/release/package-vm-menubar.sh"),
                    "--ad-hoc-sign",
                    "20261219.1",
                    str(bins / "sheprd-vm-menubar"),
                    str(bins / "sheprd-machine-broker"),
                    str(bins / "sheprd-vm"),
                    str(disk),
                    str(out),
                ],
                check=True,
                capture_output=True,
                text=True,
            )
            app = Path(result.stdout.strip())
            self.assertEqual(app.resolve(), (out / "SheprdVMMenuBar.app").resolve())
            self.assertTrue((app / "Contents/MacOS/sheprd-vm-menubar").is_file())
            self.assertTrue((app / "Contents/MacOS/sheprd-machine-broker").is_file())
            self.assertTrue((app / "Contents/Helpers/SheprdVM.app/Contents/MacOS/sheprd-vm").is_file())
            self.assertTrue((app / "Contents/Resources/LICENSE").is_file())
            self.assertTrue((app / "Contents/Resources/NOTICE").is_file())
            self.assertTrue((app / "Contents/Resources/Sheprd.icns").is_file())
            self.assertEqual((app / "Contents/Resources/MachineAgent.img").read_bytes(), b"disk")

            def plist_get(plist_path: Path, key: str) -> str:
                return subprocess.check_output(
                    ["plutil", "-extract", key, "raw", str(plist_path)],
                    text=True,
                ).strip()

            main_plist = app / "Contents/Info.plist"
            vm_plist = app / "Contents/Helpers/SheprdVM.app/Contents/Info.plist"
            self.assertEqual(plist_get(main_plist, "CFBundleIdentifier"), "so.pen.sheprd.vm-menubar")
            self.assertEqual(plist_get(main_plist, "CFBundleShortVersionString"), "20261219.1")
            self.assertEqual(plist_get(main_plist, "LSUIElement"), "true")
            self.assertEqual(plist_get(vm_plist, "CFBundleIdentifier"), "so.pen.sheprd.vm-menubar.vm")
            self.assertEqual(plist_get(vm_plist, "CFBundleShortVersionString"), "20261219.1")

            for forbidden in ("NSAccessibilityUsageDescription", "NSScreenCaptureUsageDescription"):
                probe = subprocess.run(
                    ["plutil", "-extract", forbidden, "raw", str(main_plist)],
                    capture_output=True,
                )
                self.assertNotEqual(probe.returncode, 0, forbidden)

            subprocess.run(["codesign", "--verify", "--deep", "--strict", str(app)], check=True)


if __name__ == "__main__":
    unittest.main()
