#!/usr/bin/env python3
"""Build deterministic, source-only relay release assets without a checkout copy."""
import argparse
import gzip
import io
import re
import tarfile
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
RELAY = ROOT / 'crates/sheprd-relay'
IMAGE = 'ghcr.io/sheprd-labs/sheprd-relay'
VERSION = tomllib.loads((RELAY / 'Cargo.toml').read_text())['package']['version']


def archive(path, files):
    # Never glob a deployment directory: it may contain live operator state.
    with path.open('wb') as raw, gzip.GzipFile(filename='', fileobj=raw, mode='wb', mtime=0) as out:
        with tarfile.open(mode='w', fileobj=out) as tar:
            for name, source in sorted(files.items()):
                data = source.read_bytes() if isinstance(source, Path) else source
                info = tarfile.TarInfo(name)
                info.size = len(data)
                info.mode = 0o755 if name.endswith('.sh') else 0o644
                tar.addfile(info, io.BytesIO(data))


def build(directory, digest):
    if not re.fullmatch(r'sha256:[0-9a-f]{64}', digest):
        raise ValueError('Expected an image digest')
    directory.mkdir(parents=True, exist_ok=True)
    common = {'LICENSE': RELAY / 'LICENSE', 'VERSION': f'{VERSION}\n'.encode()}
    deploy = ROOT / 'deploy/relay'
    archive(directory / 'relay-compose.tar.gz', {
        **common,
        **{name: deploy / name for name in ('compose.yml', 'Caddyfile', 'env.example', 'init.sh', 'README.md')},
        'image.txt': f'{IMAGE}@{digest}\n'.encode(),
    })
    # Reuse Android's proof and framing implementation without its app proxy,
    # tunnel, fleet model or Android SDK. Gradle reads the same dependency pins.
    files = {
        **common,
        'PROTOCOL.md': RELAY / 'PROTOCOL.md',
        'README.md': RELAY / 'CLIENTS.md',
        'kotlin/gradle/libs.versions.toml': ROOT / 'android/gradle/libs.versions.toml',
        'kotlin/src/main/kotlin/RelayProtocol.kt': ROOT / 'android/core-relay/src/main/kotlin/org/sheprd/relay/RelayProtocol.kt',
    }
    for pattern in ('typescript/*.ts', 'typescript/*.mjs', 'vectors/*.json', 'kotlin/*.gradle.kts', 'kotlin/src/**/*.kt'):
        for source in RELAY.glob(pattern):
            files[source.relative_to(RELAY).as_posix()] = source
    archive(directory / 'relay-clients.tar.gz', files)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('directory', type=Path)
    parser.add_argument('digest')
    args = parser.parse_args()
    build(args.directory, args.digest)
