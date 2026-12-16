#!/usr/bin/env python3
"""Promote an already signed main image. Only invoked by relay-release.yml."""
import hashlib
import json
import os
import re
import subprocess
import urllib.error
import urllib.request
from pathlib import Path

from relay_dist import IMAGE, VERSION, build

REPO = 'sheprd-labs/sheprd'
SIGNER = f'https://github.com/{REPO}/.github/workflows/relay-image.yml@refs/heads/main'
ISSUER = 'https://token.actions.githubusercontent.com'
SEMVER = r'(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)'


def require(condition, reason):
    if not condition:
        raise SystemExit(reason)


def output(*args):
    return subprocess.check_output(args, text=True).strip()


def api(path):
    return json.loads(output('gh', 'api', f'repos/{REPO}/{path}'))


def check_ref(tag, sha, ref):
    require(re.fullmatch(SEMVER, VERSION) and tag == 'relay-v' + VERSION, 'Wrong relay version')
    require(re.fullmatch('[a-f0-9]{40}', sha) and ref == {'type': 'commit', 'sha': sha},
            'Expected a lightweight relay tag on this main commit')


def manifest(reference):
    return json.loads(output('docker', 'buildx', 'imagetools', 'inspect', reference, '--format', '{{json .Manifest}}'))


def verify_image(sha):
    index = manifest(f'{IMAGE}:sha-{sha[:12]}')
    platforms = {(m['platform']['os'], m['platform']['architecture']) for m in index['manifests'] if 'platform' in m}
    require({('linux', 'amd64'), ('linux', 'arm64')} <= platforms, 'Missing Linux platform')
    digest = index['digest']
    require(re.fullmatch('sha256:[0-9a-f]{64}', digest), 'Invalid image digest')
    subprocess.run(['cosign', 'verify', '--certificate-identity', SIGNER, '--certificate-oidc-issuer', ISSUER,
                    '--certificate-github-workflow-sha', sha, f'{IMAGE}@{digest}'], check=True)
    return digest


def tags_to_create(tags, digest):
    """Never replace a patch tag or move a minor alias backwards on retry."""
    minor, patch = VERSION.rsplit('.', 1)
    require(tags.get(VERSION, digest) == digest, 'Existing version has a different digest')
    if VERSION not in tags:
        yield VERSION
    newer = any(re.fullmatch(SEMVER, t) and t.startswith(minor + '.') and int(t.split('.')[2]) > int(patch)
                for t in tags)
    if not newer and tags.get(minor) != digest:
        yield minor


def promote_image(names, digest):
    if not names:
        return
    source = f'{IMAGE}@{digest}'
    scratch = f'{IMAGE}:staging-{digest.split(":")[1]}'
    for dest in [scratch, *(f'{IMAGE}:{name}' for name in names)]:
        subprocess.run(['docker', 'buildx', 'imagetools', 'create', '--tag', dest, source], check=True)
        require(manifest(dest)['digest'] == digest, 'Image promotion changed the manifest')


def registry_checksum():
    request = urllib.request.Request('https://index.crates.io/sh/ep/sheprd-relay',
                                     headers={'User-Agent': f'Sheprd Relay (https://github.com/{REPO})'})
    try:
        with urllib.request.urlopen(request, timeout=20) as response:
            for line in response:
                entry = json.loads(line)
                if entry['vers'] == VERSION:
                    require(not entry['yanked'], 'Version was yanked')
                    return entry['cksum']
    except urllib.error.HTTPError as error:
        if error.code != 404:
            raise
    return None


def checksum(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def release():
    token = os.environ.pop('CARGO_REGISTRY_TOKEN', '')
    tag, sha = os.environ['RELAY_TAG'], os.environ['GITHUB_SHA']
    require(os.environ['GITHUB_REPOSITORY'] == REPO and os.environ['GITHUB_REF'] == 'refs/heads/main'
            and os.environ['GITHUB_EVENT_NAME'] == 'workflow_dispatch', 'Only a manual main run may publish')
    require(tag == 'relay-v' + VERSION and output('git', 'rev-parse', 'HEAD') == sha, 'Wrong checkout or tag')
    ref = api(f'git/ref/tags/{tag}')['object']
    check_ref(tag, sha, {key: ref[key] for key in ('type', 'sha')})
    digest = verify_image(sha)
    pages = json.loads(output('gh', 'api', '--paginate', '--slurp',
                              'orgs/sheprd-labs/packages/container/sheprd-relay/versions?per_page=100'))
    tags = {t: v['name'] for page in pages for v in page for t in v['metadata']['container']['tags']}
    require(tags.get(f'sha-{sha[:12]}') == digest, 'Commit tag changed')
    promote = list(tags_to_create(tags, digest))
    directory = Path('target/relay-release')
    build(directory, digest)
    assets = [directory / f'relay-{kind}.tar.gz' for kind in ('compose', 'clients')]
    archive = Path(f'target/package/sheprd-relay-{VERSION}.crate')
    crate_hash = checksum(archive)
    notes = f'''Sheprd Relay {VERSION} · wire protocol v1 · commit `{sha}`

Rust: `cargo install sheprd-relay --version ={VERSION} --locked` (crate SHA-256 `{crate_hash}`).

```sh
cosign verify --certificate-identity {SIGNER} --certificate-oidc-issuer {ISSUER} --certificate-github-workflow-sha {sha} {IMAGE}@{digest}
```

[Install, upgrade or roll back](https://github.com/{REPO}/blob/{sha}/deploy/relay/README.md#any-host-with-docker) · [Clients](https://github.com/{REPO}/blob/{sha}/crates/sheprd-relay/CLIENTS.md)

''' + '\n'.join(f'- `{path.name}` SHA-256 `{checksum(path)}`' for path in assets)
    # List drafts too so a partially uploaded release can resume safely.
    match = output('gh', 'api', '--paginate', f'repos/{REPO}/releases?per_page=100',
                   '--jq', f'.[] | select(.tag_name == "{tag}") | {{body, draft, assets}}')
    existing = json.loads(match) if match else None
    pending = []
    if existing:
        require((existing['body'] or '').replace('\r\n', '\n').strip() == notes.strip(), 'Release notes mismatch')
        hashes = {a['name']: a.get('digest') for a in existing['assets']}
        for path in assets:
            if path.name not in hashes:
                require(existing['draft'], 'Public release missing asset')
                pending.append(path)
            else:
                require(hashes[path.name] == 'sha256:' + checksum(path), 'Release asset mismatch')
    else:
        pending = assets
    recorded = registry_checksum()
    if recorded is None:
        require(token, 'Missing crates.io publisher in relay-release environment')
        subprocess.run(['cargo', 'publish', '--locked', '--no-verify', '-p', 'sheprd-relay', '--registry', 'crates-io'],
                       env={**os.environ, 'CARGO_REGISTRY_TOKEN': token}, check=True)
        recorded = registry_checksum()
    require(recorded == crate_hash, 'Check registry propagation or existing crate checksum before retrying')
    promote_image(promote, digest)
    if not existing:
        subprocess.run(['gh', 'release', 'create', tag, '--draft', '--verify-tag', '--title', f'Sheprd Relay {VERSION}',
                        '--notes', notes], check=True)
    for path in pending:
        subprocess.run(['gh', 'release', 'upload', tag, path], check=True)
    if not existing or existing['draft']:
        subprocess.run(['gh', 'release', 'edit', tag, '--draft=false', '--latest=false'], check=True)


if __name__ == '__main__':
    release()
