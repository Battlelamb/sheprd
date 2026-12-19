"""Nix builds cover bundle inputs and approved contributor pull requests."""

import fnmatch
import itertools
from pathlib import Path
import re
import tomllib
import unittest

import test_ci_policy as policy


ROOT = Path(__file__).resolve().parents[3]
WORKFLOW = (ROOT / ".github/workflows/nix.yml").read_text()
JOBS = {"build": WORKFLOW.split("\njobs:\n  build:\n", 1)[1]}


class NixWorkflowTests(unittest.TestCase):
    @staticmethod
    def patterns(event):
        section = re.search(rf"^  {event}:\n((?:    .*\n)+)", WORKFLOW, re.M)[1]
        return re.findall(r"^      - (.+)$", section, re.M)

    def test_bundle_input_changes_trigger_main_builds(self):
        inputs = [
            "flake.nix", "flake.lock", "Cargo.lock", "rust-toolchain.toml",
            "LICENSE", "NOTICE", "crates/sheprd-gpui/SOUND-NOTICE.md",
            "scripts/release/herdr-core.json",
            ".github/workflows/nix.yml",
        ]
        for directory in ("assets/macos", "assets/icons", "macos/sheprd-nearby"):
            inputs.extend(path.relative_to(ROOT).as_posix() for path in (ROOT / directory).rglob("*")
                          if path.is_file())
        patterns = self.patterns("push")
        for path in inputs:
            with self.subTest(path=path):
                self.assertTrue(any(fnmatch.fnmatchcase(path, pattern) for pattern in patterns))

    def test_pull_requests_build_only_for_the_flake_and_toolchain(self):
        # Three cold flake builds are too slow for every lockfile bump; main
        # and every release build the rest.
        self.assertEqual(self.patterns("pull_request"),
                         ["flake.nix", "flake.lock", "rust-toolchain.toml", ".github/workflows/nix.yml"])

    def test_contributor_pull_requests_run_in_the_upstream_repository(self):
        for repository, actor in itertools.product(
                ("sheprd-labs/sheprd", "penso/herdr-gpui", "other/sheprd"),
                ("contributor", "penso")):
            context = policy.CiPolicy().context(**{
                "github.repository": repository,
                "github.triggering_actor": actor,
            })
            self.assertEqual(policy.condition_matches("build", context, JOBS), repository != "other/sheprd")

    def test_non_pr_builds_keep_the_owner_main_boundary(self):
        for event, ref, actor, triggering_actor in itertools.product(
                ("push", "workflow_dispatch", "pull_request_target", "workflow_run"),
                ("refs/heads/main", f"refs/heads/release/{'a' * 40}", "refs/heads/topic"),
                ("penso", "contributor"), ("penso", "contributor")):
            context = policy.CiPolicy().context(**{
                "github.event_name": event, "github.ref": ref,
                "github.actor": actor, "github.triggering_actor": triggering_actor,
            })
            expected = (event in ("push", "workflow_dispatch")
                        and (ref == "refs/heads/main" or ref.startswith("refs/heads/release/"))
                        and actor == triggering_actor == "penso")
            self.assertEqual(policy.condition_matches("build", context, JOBS), expected)

    def test_pr_builds_have_no_persisted_credentials_or_secrets(self):
        self.assertIn("\npermissions: {}\n", WORKFLOW)
        self.assertIn("\n      contents: read\n", JOBS["build"])
        self.assertIn("persist-credentials: false", JOBS["build"])
        for forbidden in ("secrets.", "secrets[", "secrets:", "environment:", "id-token:"):
            self.assertNotIn(forbidden, JOBS["build"])

    def test_flake_fileset_includes_embedded_linux_guest_agent_files(self):
        seed = (ROOT / "crates/sheprd-machine-host/src/install/seed.rs").read_text()
        flake = (ROOT / "flake.nix").read_text()
        embedded = re.findall(r'include_(?:bytes|str)!\("[^"]*(linux/sheprd-machine-agent/[^"]+)"\)', seed)
        self.assertTrue(embedded)
        for path in embedded:
            with self.subTest(path=path):
                self.assertIn(f"./{path}", flake)

    def test_flake_output_hashes_match_cargo_lock_git_dependencies(self):
        lock = tomllib.loads((ROOT / "Cargo.lock").read_text())
        git_packages = {}
        for package in lock["package"]:
            source = package.get("source", "")
            if source.startswith("git+"):
                git_packages[f"{package['name']}-{package['version']}"] = source
        self.assertTrue(git_packages)
        moonframe = next(
            package for package in lock["package"] if package["name"] == "moonframe"
        )
        flake = (ROOT / "flake.nix").read_text()
        hash_rev = re.search(r'moonframeHashRev\s*=\s*"([0-9a-f]{40})";', flake)
        self.assertIsNotNone(hash_rev, "flake.nix must record moonframeHashRev for moonframeHash")
        self.assertEqual(
            hash_rev[1],
            moonframe["source"].rsplit("#", 1)[1],
            "flake.nix moonframeHash/moonframeHashRev is out of date with Cargo.lock",
        )
        raw_keys = re.findall(r'outputHashes\."([^"]+)"\s*=', flake)
        self.assertTrue(raw_keys)
        resolved = [
            key.replace("${moonframePackage.version}", moonframe["version"])
            for key in raw_keys
        ]
        for key in resolved:
            self.assertIn(
                key,
                git_packages,
                f"flake.nix outputHashes entry {key!r} has no matching git dependency in Cargo.lock",
            )
        covered_revs = {git_packages[key].rsplit("#", 1)[1] for key in resolved}
        required_revs = {source.rsplit("#", 1)[1] for source in git_packages.values()}
        self.assertEqual(
            covered_revs,
            required_revs,
            "flake.nix outputHashes must cover every distinct git revision in Cargo.lock",
        )
