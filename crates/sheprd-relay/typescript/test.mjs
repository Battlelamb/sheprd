import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { createInterface } from 'node:readline';
import { once } from 'node:events';
import { test } from 'node:test';
import { address, dial, dialProof, generateKey, publicKey } from './relay.ts';

const vector = JSON.parse(readFileSync(new URL('../vectors/websocket.json', import.meta.url)));
test('Rust v1 proof bytes and endpoint normalization', () => {
  const route = vector.listener.route_text;
  for (const v of vector.endpoints) {
    assert.deepEqual(address(v.endpoint, route), { name: v.proof_name, url: v.dial });
  }
  assert.equal(Buffer.from(dialProof(vector.proof_name, vector.nonce_text, route)).toString('hex'), vector.dial_signed);
  assert.throws(() => address('ws://relay.example.org', route));
  assert.throws(() => address('https://example.org', '../bad'));
});

test('Rust listener refuses unknown key and echoes framed test bytes', { timeout: 25000 }, async t => {
  const pair = await generateKey();
  const relay = spawn(process.env.RELAY_FIXTURE ?? 'target/debug/examples/local_relay', [await publicKey(pair)],
    { stdio: ['ignore', 'pipe', 'inherit'] });
  t.after(() => relay.kill());
  const lines = createInterface({ input: relay.stdout });
  const [line] = await Promise.race([once(lines, 'line'), once(relay, 'exit').then(() => { throw Error('fixture stopped'); })]);
  const [endpoint, route] = line.split(' ');
  await assert.rejects(dial(endpoint, route, await generateKey()), /offline/);
  const session = await dial(endpoint, route, pair);
  t.after(() => session.close());
  const expected = Uint8Array.of(0, 2, 65, 66);
  session.send(expected);
  const reader = session.readable.getReader();
  const received = [];
  while (received.length < expected.length) {
    const { done, value } = await reader.read();
    assert.ok(!done);
    received.push(...value);
  }
  assert.deepEqual(received, [...expected]);
});
