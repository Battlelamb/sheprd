// WebSocket dialer for a same-origin browser or Node with Web Crypto.
// A session transports bytes, not messages. Authenticate and encrypt them
// before sending application data. No cross-origin bypass or automatic retry.
const text = new TextEncoder();
const signing = { name: 'ECDSA', namedCurve: 'P-256' };

export function generateKey(): Promise<CryptoKeyPair> {
  return crypto.subtle.generateKey(signing, false, ['sign', 'verify']);
}

function encode(bytes: Uint8Array): string {
  return btoa(String.fromCharCode(...bytes)).replaceAll('+', '-').replaceAll('/', '_').replace(/=+$/, '');
}

function decode32(value: string): Uint8Array {
  if (typeof value !== 'string' || !/^[A-Za-z0-9_-]{43}$/.test(value)) throw Error('Invalid relay ID');
  const bytes = Uint8Array.from(atob(value.replaceAll('-', '+').replaceAll('_', '/')), c => c.charCodeAt(0));
  if (encode(bytes) !== value) throw Error('Noncanonical relay ID');
  return bytes;
}

/** The only part of a dial key to give the listener. */
export async function publicKey(pair: CryptoKeyPair): Promise<string> {
  const raw = new Uint8Array(await crypto.subtle.exportKey('raw', pair.publicKey));
  if (raw.length !== 65 || raw[0] !== 4) throw Error('Expected a P-256 public key');
  return encode(Uint8Array.of(2 | (raw[64] & 1), ...raw.slice(1, 33)));
}

export function dialProof(name: string, nonce: string, route: string): Uint8Array<ArrayBuffer> {
  return Uint8Array.of(...text.encode('sheprd-relay/dial/v1\0'), ...text.encode(name).slice(0, 255),
    0, ...decode32(nonce), ...decode32(route));
}

export function address(endpoint: string, route: string) {
  decode32(route);
  const url = new URL(endpoint.includes('://') ? endpoint : `https://${endpoint}`);
  const local = ['localhost', '127.0.0.1', '[::1]'].includes(url.hostname);
  if (url.username || url.password || url.search || url.hash ||
      (!['https:', 'wss:'].includes(url.protocol) && !(local && ['http:', 'ws:'].includes(url.protocol)))) {
    throw Error('Expected a secure relay endpoint or loopback URL');
  }
  const name = url.host + url.pathname.replace(/\/+$/, '');
  return { name, url: `${['http:', 'ws:'].includes(url.protocol) ? 'ws' : 'wss'}://${name}/v1/dial/${route}` };
}

export interface Session {
  readable: ReadableStream<Uint8Array>;
  send(bytes: Uint8Array): void;
  close(): void;
}

export async function dial(endpoint: string, route: string, pair: CryptoKeyPair): Promise<Session> {
  const target = address(endpoint, route);
  const key = await publicKey(pair);
  const socket = new WebSocket(target.url);
  socket.binaryType = 'arraybuffer';
  return new Promise((resolve, reject) => {
    let state: 'challenge' | 'signing' | 'status' | 'open' | 'closed' = 'challenge';
    let reader: ReadableStreamDefaultController<Uint8Array>;
    const limit = 1024 * 1024;
    const timer = setTimeout(() => finish(Error('Relay handshake timed out')), 30000);
    function finish(error?: Error) {
      if (state === 'closed') return;
      clearTimeout(timer);
      const open = state === 'open';
      state = 'closed';
      if (!open) reject(error ?? Error('Relay closed during handshake'));
      else if (error) reader.error(error);
      else reader.close();
      socket.close();
    }
    socket.onerror = () => finish(Error('Relay connection failed'));
    // 4000 is the relay's end of stream: the peer closed. Queued bytes stay readable.
    socket.onclose = e => finish(state === 'open' && e.wasClean && (e.code === 1000 || e.code === 4000)
      ? undefined : Error(`Relay closed (${e.code})`));
    socket.onmessage = async ({ data }) => {
      try {
        if (state === 'open') {
          if (!(data instanceof ArrayBuffer) || data.byteLength > 65536 || (reader.desiredSize ?? 0) <= 0) {
            throw Error('Invalid frame or slow reader');
          }
          if (data.byteLength) reader.enqueue(new Uint8Array(data));
          return;
        }
        if (typeof data !== 'string' || data.length > 4096) throw Error('Invalid control frame');
        const msg = JSON.parse(data);
        if (state === 'challenge' && msg.t === 'challenge' && msg.version === 1) {
          state = 'signing';
          const signature = await crypto.subtle.sign({ name: 'ECDSA', hash: 'SHA-256' },
            pair.privateKey, dialProof(target.name, msg.nonce, route));
          if (socket.readyState !== WebSocket.OPEN) return;
          state = 'status';
          socket.send(JSON.stringify({ key, signature: encode(new Uint8Array(signature)) }));
          return;
        }
        if (state !== 'status' || msg.t !== 'status') throw Error('Unexpected relay message');
        if (msg.status !== 'ok') throw Error(msg.status === 'offline' ? 'Relay offline' : 'Relay refused dial');
        clearTimeout(timer);
        state = 'open';
        resolve({
          readable: new ReadableStream<Uint8Array>({
            start(controller) { reader = controller; },
            cancel() { state = 'closed'; socket.close(); },
          }, new ByteLengthQueuingStrategy({ highWaterMark: limit })),
          send(bytes) {
            if (socket.readyState !== WebSocket.OPEN || socket.bufferedAmount + bytes.length > limit) {
              throw Error('Relay closed or send queue full');
            }
            for (let i = 0; i < bytes.length; i += 16384) socket.send(bytes.slice(i, i + 16384));
          },
          close() { finish(); },
        });
      } catch (error) {
        finish(error instanceof Error ? error : Error('Relay error'));
      }
    };
  });
}
