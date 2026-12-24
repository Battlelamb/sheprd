#!/usr/bin/env python3
"""Smoke test the packaged binary, not a user's relay or daemon."""
import http.client
import json
import os
from pathlib import Path
import secrets
import socket
import subprocess
import sys
import tempfile
import time


# A relay that exits is told at once; a slow one only means a busy runner.
START_TIMEOUT = 30


def ready(server, address):
    deadline = time.monotonic() + START_TIMEOUT
    while time.monotonic() < deadline:
        if server.poll() is not None:
            raise RuntimeError('Relay exited before startup')
        conn = http.client.HTTPConnection(address, timeout=1)
        try:
            conn.request('GET', '/v1/info')
            return json.load(conn.getresponse())
        except (ConnectionRefusedError, TimeoutError):
            time.sleep(0.05)
        finally:
            conn.close()
    raise TimeoutError('Relay not ready')


def check(binary, example):
    token = secrets.token_hex(32)
    env = {k: v for k, v in os.environ.items() if not k.startswith('RELAY_')}
    private = dict(env, RELAY_LISTEN_TOKEN=token)
    with tempfile.TemporaryDirectory() as identity:
        pin = None
        for _ in range(2):
            with socket.socket() as probe:
                probe.bind(('127.0.0.1', 0))
                address = f'127.0.0.1:{probe.getsockname()[1]}'
            cmd = [binary, '--listen', address, '--public-host', address, '--metrics', 'off',
                   '--quic', '127.0.0.1:0', '--quic-identity-dir', identity]
            with subprocess.Popen(cmd, env=private) as server:
                try:
                    info = ready(server, address)
                    if not info['listen_token'] or not info['websocket'] or not info['quic']['pin']:
                        raise RuntimeError('Expected private relay with both transports')
                    if pin and info['quic']['pin'] != pin:
                        raise RuntimeError('QUIC identity changed on restart')
                    pin = info['quic']['pin']
                    echo = [example, f'http://{address}']
                    refused = subprocess.run(echo, env=env, capture_output=True, timeout=10)
                    if not refused.returncode or b'Unreachable' not in refused.stderr:
                        raise RuntimeError('Missing listen token was not refused')
                    subprocess.run(echo, env=private, check=True, timeout=10)
                finally:
                    server.terminate()
                    try:
                        server.wait(timeout=3)
                    except subprocess.TimeoutExpired:
                        server.kill()
    print('Private listener, encrypted echo and stable QUIC pin verified')


if __name__ == '__main__':
    target = Path(sys.argv[1]).resolve()
    check(target / 'sheprd-relay', target / 'examples/encrypted_echo')
