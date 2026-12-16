"""Exercise the real process protocol offline with a private profile."""

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

PROVIDER = Path(__file__).parent / "moondata/providers/sheprd_data/data.py"


class DashboardProvider(unittest.TestCase):
    def test_only_dashboard_can_grant_and_revoke_the_current_definition(self):
        with tempfile.TemporaryDirectory() as directory:
            profile = dict(os.environ, HOME=directory, XDG_STATE_HOME=directory,
                           XDG_CONFIG_HOME=directory, MOONFRAME_PROFILE="dashboard-test")

            def serve(*commands):
                lines = [json.dumps({"from": owner, "message": message}) + "\n"
                         for owner, message in commands]
                result = subprocess.run(
                    [sys.executable, "-I", "-B", str(PROVIDER)],
                    input="".join(lines), text=True, capture_output=True,
                    env=profile, timeout=10, check=True,
                )
                return [json.loads(line) for line in result.stdout.splitlines()]

            initial, = serve()
            item = initial["packages"]["github"]
            self.assertFalse(item["allowed"])
            self.assertEqual(item["target"], "https://www.githubstatus.com/api/v2/components.json")
            self.assertEqual(item["fields"], ["name", "status"])
            grant = {"grant": "github", "allow": True, "fingerprint": item["fingerprint"]}
            _, denied = serve(
                ("other", grant),
                ("dashboard", {"window": "one", "sources": ["github"]}),
            )
            self.assertIn("error", denied["results"]["github"])
            self.assertFalse(denied["packages"]["github"]["allowed"])
            _, stale = serve(("dashboard", dict(grant, fingerprint="old")))
            self.assertFalse(stale["packages"]["github"]["allowed"])
            _, allowed = serve(("dashboard", grant))
            self.assertTrue(allowed["packages"]["github"]["allowed"])
            self.assertEqual(allowed["results"], {})
            restored, revoked = serve(("dashboard", dict(grant, allow=False)))
            self.assertTrue(restored["packages"]["github"]["allowed"])
            self.assertFalse(revoked["packages"]["github"]["allowed"])
            self.assertNotIn("github", revoked["catalog"])


if __name__ == "__main__":
    unittest.main()
