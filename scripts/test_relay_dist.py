#!/usr/bin/env python3
"""Credential-free release, standalone Compose and generic droplet tests."""
import io
import json
import os
import shutil
import subprocess
import tarfile
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from relay_dist import IMAGE, ROOT, VERSION, build
from relay_release import REPO, SIGNER, check_ref, promote_image, release, tags_to_create, verify_image

DIGEST = 'sha256:' + 'a' * 64
SHA = 'b' * 40
DEPLOY = ROOT / 'deploy/relay'


class Promotion(unittest.TestCase):
    @patch('relay_release.manifest', return_value={'digest': 'different'})
    @patch('relay_release.subprocess.run')
    def test_changed_manifest_never_reaches_a_release_tag(self, run, _manifest):
        with self.assertRaises(SystemExit):
            promote_image([VERSION], DIGEST)
        run.assert_called_once()
        self.assertTrue(run.call_args.args[0][-2].startswith(IMAGE + ':staging-'))

    def test_image_aliases_follow_signing(self):
        workflow = (ROOT / '.github/workflows/relay-image.yml').read_text()
        self.assertLess(workflow.index('cosign sign --yes'), workflow.index('--tag "$IMAGE:latest"'))

    def test_lightweight_tag_for_exact_commit(self):
        tag = 'relay-v' + VERSION
        ref = {'type': 'commit', 'sha': SHA}
        check_ref(tag, SHA, ref)
        for wrong, changed in [(tag, {'sha': 'c' * 40}), (tag, {'type': 'tag'}), ('v' + VERSION, {})]:
            with self.assertRaises(SystemExit):
                check_ref(wrong, SHA, {**ref, **changed})

    @patch('relay_release.subprocess.run')
    @patch('relay_release.manifest')
    def test_signer_bound_to_digest_and_commit(self, manifest, run):
        platforms = [{'platform': {'os': 'linux', 'architecture': arch}} for arch in ('arm64', 'amd64')]
        manifest.return_value = {'digest': DIGEST, 'manifests': platforms}
        self.assertEqual(verify_image(SHA), DIGEST)
        manifest.assert_called_once_with(f'{IMAGE}:sha-{SHA[:12]}')
        for value in (SIGNER, SHA, IMAGE + '@' + DIGEST):
            self.assertIn(value, run.call_args.args[0])
        platforms.pop()
        with self.assertRaises(SystemExit):
            verify_image(SHA)

    @patch('relay_release.VERSION', '1.2.9')
    def test_never_overwrite_or_downgrade(self):
        self.assertEqual(list(tags_to_create({}, DIGEST)), ['1.2.9', '1.2'])
        self.assertEqual(list(tags_to_create({'1.2.9': DIGEST}, DIGEST)), ['1.2'])
        self.assertEqual(list(tags_to_create({'1.2.9': DIGEST, '1.2': DIGEST}, DIGEST)), [])
        self.assertEqual(list(tags_to_create({'1.2.10': 'newer'}, DIGEST)), ['1.2.9'])
        with self.assertRaises(SystemExit):
            list(tags_to_create({'1.2.9': 'other'}, DIGEST))


    @patch.dict(os.environ, GITHUB_REPOSITORY=REPO, GITHUB_REF='refs/heads/main',
                GITHUB_EVENT_NAME='workflow_dispatch', GITHUB_SHA=SHA, RELAY_TAG='relay-v' + VERSION)
    @patch('relay_release.api', return_value={'object': {'type': 'commit', 'sha': SHA}})
    @patch('relay_release.verify_image', return_value=DIGEST)
    @patch('relay_release.registry_checksum', return_value='hash')
    @patch('relay_release.checksum', return_value='hash')
    @patch('relay_release.build')
    @patch('relay_release.output')
    @patch('relay_release.subprocess.run')
    def test_retry_skips_uploaded_assets_and_published_crate(self, run, output, build_assets, *_):
        tags = [f'sha-{SHA[:12]}', VERSION, VERSION.rsplit('.', 1)[0]]
        versions = json.dumps([[{'name': DIGEST, 'metadata': {'container': {'tags': tags}}}]])
        output.side_effect = [SHA, versions, '']
        release()
        build_assets.assert_called_once()
        create, compose, clients, publish = [call.args[0] for call in run.call_args_list]
        self.assertEqual(create[:3], ['gh', 'release', 'create'])
        self.assertIn('--draft', create)
        self.assertIn('--latest=false', publish)
        partial = {'body': create[-1], 'draft': True,
                   'assets': [{'name': compose[-1].name, 'digest': 'sha256:hash'}]}
        run.reset_mock()
        output.side_effect = [SHA, versions, json.dumps(partial)]
        release()
        self.assertEqual([call.args[0] for call in run.call_args_list], [clients, publish])
        run.reset_mock()
        partial['assets'][0]['digest'] = 'wrong'
        output.side_effect = [SHA, versions, json.dumps(partial)]
        with self.assertRaises(SystemExit):
            release()
        run.assert_not_called()


class Distribution(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.env = {'PATH': str(self.root) + os.pathsep + os.environ['PATH']}

    def stub(self, name, script):
        path = self.root / name
        path.write_text('#!/bin/sh\nset -eu\n' + script)
        path.chmod(0o700)

    def test_archives_repeat_and_exclude_runtime_data(self):
        build(self.root, DIGEST)
        assets = {p.name: p.read_bytes() for p in self.root.iterdir()}
        build(self.root, DIGEST)
        for name, data in assets.items():
            self.assertEqual(data, (self.root / name).read_bytes())
            with tarfile.open(fileobj=io.BytesIO(data)) as archive:
                self.assertFalse(any(Path(p).name.startswith('.env') for p in archive.getnames()))
                if name == 'relay-compose.tar.gz':
                    self.assertEqual(archive.extractfile('image.txt').read().decode().strip(), IMAGE + '@' + DIGEST)
                    self.assertIn('Caddyfile', archive.getnames())
                else:
                    self.assertIn('kotlin/src/main/kotlin/RelayProtocol.kt', archive.getnames())
                    self.assertIn('typescript/relay.ts', archive.getnames())
                    self.assertIn('vectors/websocket.json', archive.getnames())
        with self.assertRaises(ValueError):
            build(self.root, 'latest')

    def test_bootstrap_private_and_idempotent(self):
        shutil.copy(DEPLOY / 'init.sh', self.root)
        self.stub('chown', 'test "$*" = "65532:65532 quic"\n')

        def init(*args, ok=True):
            result = subprocess.run(['bash', 'init.sh', 'relay.example.org', *args], cwd=self.root,
                                    env=self.env, text=True, capture_output=True)
            self.assertEqual(result.returncode == 0, ok, result.stderr)
            return result.stdout + result.stderr

        init(ok=False)
        (self.root / 'image.txt').write_text(IMAGE + '@' + DIGEST + '\n')
        output = init()
        env = self.root / '.env'
        config = env.read_text()
        self.assertRegex(config, r'RELAY_LISTEN_TOKEN=[0-9a-f]{64}\n')
        self.assertNotIn(config.split('RELAY_LISTEN_TOKEN=')[1].strip(), output)
        self.assertEqual(env.stat().st_mode & 0o777, 0o600)
        self.assertEqual((self.root / 'quic').stat().st_mode & 0o777, 0o700)
        (self.root / 'quic/pin').write_text('same')
        (self.root / 'bans/list').write_text('192.0.2.0/24')
        init()
        self.assertEqual(env.read_text(), config)
        self.assertEqual((self.root / 'quic/pin').read_text(), 'same')
        self.assertEqual((self.root / 'bans/list').read_text(), '192.0.2.0/24')
        env.unlink()
        init('--open')
        self.assertNotIn('LISTEN_TOKEN', env.read_text())
        init(ok=False)

    def test_generic_droplet_outputs_no_token_or_link(self):
        self.stub('doctl', '''
if [ "$3" = get ]; then echo 203.0.113.7; exit; fi
while [ $# -gt 0 ]; do
  case $1 in
    --user-data-file) cp "$2" "$TMPDIR/rendered" ;;
    --tag-name) test "$2" = example ;;
  esac
  shift
done
printf 'ID Name PublicIPv4 Region\\n123 host 203.0.113.7 nyc3\\n'
''')
        for mode in ('text', 'json'):
            env = dict(self.env, RELAY_TAG='example', RELAY_LOGIN='acme', RELAY_OUTPUT=mode, TMPDIR=str(self.root))
            out = subprocess.check_output(['bash', DEPLOY / 'create-droplet.sh', 'nyc3'], env=env, text=True)
            rendered = (self.root / 'rendered').read_text()
            self.assertIn('/root/acme-login.txt', rendered)
            self.assertNotIn('sheprd://', rendered + out)
            self.assertNotIn('token', out)
            self.assertIn('203-0-113-7.sslip.io', out)
            if mode == 'json':
                self.assertEqual(json.loads(out)['access'], 'private')


if __name__ == '__main__':
    unittest.main()
