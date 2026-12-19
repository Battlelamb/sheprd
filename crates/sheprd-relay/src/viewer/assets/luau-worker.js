// Sandboxed Luau component worker for the share viewer.
// Runs `@sheprd/ui` components in an isolated Web Worker using the Emscripten-compiled
// Luau VM (`luau.js` + `luau.wasm`) with the exact same `kit.luau`, budgets, and
// binary wire format (`Tag` in `component.h` / `Wire.kt`) as iOS and Android.
//
// Never touches share decryption keys or relay WebSockets: only component source,
// user control messages, and checked JSON element trees cross this boundary.

import createSheprdLuau from "./luau.js";

const TAG_NIL = 0;
const TAG_FALSE = 1;
const TAG_TRUE = 2;
const TAG_NUMBER = 3;
const TAG_STRING = 4;
const TAG_LIST = 5;
const TAG_MAP = 6;

const MAX_DEPTH = 100;
const MAX_ACTIVE = 16;
const MAX_SOURCE_BYTES = 32 * 1024;
const MEMORY_LIMIT = 4 * 1024 * 1024;
const INTERRUPT_LIMIT = 400_000;
const CALL_TIMEOUT_MS = 1500;
const MAX_TIMER_RUN_MS = 5000;

const encoder = new TextEncoder();
const decoder = new TextDecoder();

export function encodeWire(value) {
  const chunks = [];
  let total = 0;

  function pushBytes(bytes) {
    chunks.push(bytes);
    total += bytes.length;
  }

  function pushU8(v) {
    pushBytes(Uint8Array.of(v));
  }

  function pushU32(v) {
    const buf = new ArrayBuffer(4);
    new DataView(buf).setUint32(0, v >>> 0, true);
    pushBytes(new Uint8Array(buf));
  }

  function pushF64(v) {
    const buf = new ArrayBuffer(8);
    new DataView(buf).setFloat64(0, v, true);
    pushBytes(new Uint8Array(buf));
  }

  function pushString(text) {
    const bytes = encoder.encode(text);
    pushU32(bytes.length);
    pushBytes(bytes);
  }

  function write(val, depth) {
    if (depth > MAX_DEPTH) {
      throw new Error("Message is nested too deep");
    }
    if (val === null || val === undefined) {
      pushU8(TAG_NIL);
    } else if (typeof val === "boolean") {
      pushU8(val ? TAG_TRUE : TAG_FALSE);
    } else if (typeof val === "number") {
      pushU8(TAG_NUMBER);
      pushF64(Number.isFinite(val) ? val : 0);
    } else if (typeof val === "string") {
      pushU8(TAG_STRING);
      pushString(val);
    } else if (Array.isArray(val)) {
      pushU8(TAG_LIST);
      pushU32(val.length);
      for (let i = 0; i < val.length; i++) {
        write(val[i], depth + 1);
      }
    } else if (typeof val === "object") {
      const entries = Object.entries(val).filter(([, entry]) => entry !== undefined);
      pushU8(TAG_MAP);
      pushU32(entries.length);
      for (let i = 0; i < entries.length; i++) {
        pushString(entries[i][0]);
        write(entries[i][1], depth + 1);
      }
    } else {
      pushU8(TAG_NIL);
    }
  }

  write(value, 0);
  const out = new Uint8Array(total);
  let offset = 0;
  for (let i = 0; i < chunks.length; i++) {
    out.set(chunks[i], offset);
    offset += chunks[i].length;
  }
  return out;
}

export function decodeWire(bytes) {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  let at = 0;

  function need(count) {
    if (count < 0 || at + count > bytes.byteLength) {
      throw new Error("The component's view cannot be read");
    }
  }

  function readU8() {
    need(1);
    const value = view.getUint8(at);
    at += 1;
    return value;
  }

  function readU32() {
    need(4);
    const value = view.getUint32(at, true);
    at += 4;
    return value;
  }

  function readF64() {
    need(8);
    const value = view.getFloat64(at, true);
    at += 8;
    return value;
  }

  function readString() {
    const length = readU32();
    need(length);
    const slice = bytes.subarray(at, at + length);
    at += length;
    return decoder.decode(slice);
  }

  function read(depth) {
    if (depth > MAX_DEPTH) {
      throw new Error("The component's view is nested too deep");
    }
    const tag = readU8();
    switch (tag) {
      case TAG_NIL:
        return null;
      case TAG_FALSE:
        return false;
      case TAG_TRUE:
        return true;
      case TAG_NUMBER:
        return readF64();
      case TAG_STRING:
        return readString();
      case TAG_LIST: {
        const count = readU32();
        if (count > bytes.byteLength - at) {
          throw new Error("The component's view cannot be read");
        }
        const list = new Array(count);
        for (let i = 0; i < count; i++) {
          list[i] = read(depth + 1);
        }
        return list;
      }
      case TAG_MAP: {
        const count = readU32();
        if (count > bytes.byteLength - at) {
          throw new Error("The component's view cannot be read");
        }
        const map = Object.create(null);
        const plain = {};
        for (let i = 0; i < count; i++) {
          const key = readString();
          const val = read(depth + 1);
          map[key] = val;
          if (key !== "__proto__" && key !== "constructor" && key !== "prototype") {
            plain[key] = val;
          }
        }
        return plain;
      }
      default:
        throw new Error(`The component's view cannot be read: ${tag}`);
    }
  }

  return read(0);
}

export function createRuntime(wasm, emit, options = null) {
  const maxActive = options?.maxActive ?? MAX_ACTIVE;
  const memoryLimit = options?.memoryLimit ?? MEMORY_LIMIT;
  const interruptLimit = options?.interruptLimit ?? INTERRUPT_LIMIT;
  const callTimeoutMs = options?.callTimeoutMs ?? CALL_TIMEOUT_MS;
  const schedule = options?.setTimeout ?? setTimeout;
  const cancel = options?.clearTimeout ?? clearTimeout;
  const now = options?.now ?? (() => Date.now());

  // Map preserves insertion order: oldest live slot is evicted when full.
  const slots = new Map();

  function readOutBytes(handle) {
    const len = wasm._component_out_len(handle);
    if (!len) return new Uint8Array(0);
    const ptr = wasm._component_out_ptr(handle);
    return wasm.HEAPU8.slice(ptr, ptr + len);
  }

  function readOutError(handle) {
    const bytes = readOutBytes(handle);
    return bytes.length ? decoder.decode(bytes) : "The component failed";
  }

  function withBuffer(bytes, fn) {
    const ptr = wasm._luau_alloc(bytes.length);
    if (!ptr) throw new Error("Out of memory");
    try {
      wasm.HEAPU8.set(bytes, ptr);
      return fn(ptr, bytes.length);
    } finally {
      wasm._luau_free(ptr);
    }
  }

  function cancelTimer(slot) {
    if (slot.timerId !== null) {
      cancel(slot.timerId);
      slot.timerId = null;
    }
  }

  function destroySlot(key) {
    const slot = slots.get(key);
    if (!slot) return;
    cancelTimer(slot);
    if (slot.handle) {
      wasm._component_destroy(slot.handle);
      slot.handle = 0;
    }
    slots.delete(key);
  }

  function evictOldest() {
    const oldest = slots.keys().next();
    if (oldest.done) return;
    const key = oldest.value;
    const slot = slots.get(key);
    const run = slot.run;
    destroySlot(key);
    emit({ type: "paused", key, run });
  }

  function renderSlot(slot) {
    if (!wasm._component_view(slot.handle)) {
      const error = readOutError(slot.handle);
      destroySlot(slot.key);
      emit({ type: "failed", key: slot.key, run: slot.run, heard: slot.heard, error });
      return false;
    }
    const bytes = readOutBytes(slot.handle);
    let tree = null;
    if (bytes.length) {
      try {
        tree = decodeWire(bytes);
      } catch (err) {
        destroySlot(slot.key);
        emit({
          type: "failed",
          key: slot.key,
          run: slot.run,
          heard: slot.heard,
          error: err.message || "The component's view cannot be read"
        });
        return false;
      }
    }
    emit({ type: "drawn", key: slot.key, run: slot.run, heard: slot.heard, tree });
    return true;
  }

  function load(key, run, source) {
    destroySlot(key);
    const bytes = encoder.encode(typeof source === "string" ? source : "");
    if (bytes.byteLength > MAX_SOURCE_BYTES) {
      emit({
        type: "failed",
        key,
        run,
        heard: 0,
        error: "Component source exceeds the 32 KB limit"
      });
      return;
    }
    while (slots.size >= maxActive) {
      evictOldest();
    }
    const handle = wasm._component_create(memoryLimit, interruptLimit, callTimeoutMs);
    if (!handle) {
      emit({ type: "failed", key, run, heard: 0, error: "Could not start the Luau runtime" });
      return;
    }
    const slot = {
      key,
      run,
      handle,
      heard: 0,
      timerId: null,
      untouchedMs: 0
    };
    slots.set(key, slot);

    const ok = withBuffer(bytes, (ptr, len) => wasm._component_load(handle, ptr, len));
    if (!ok) {
      const error = readOutError(handle);
      destroySlot(key);
      emit({ type: "failed", key, run, heard: 0, error });
      return;
    }
    renderSlot(slot);
  }

  function deliver(key, run, msg, fromTimer) {
    const slot = slots.get(key);
    if (!slot || slot.run !== run) return;
    if (fromTimer) {
      // Timers may keep a component running for at most 5s of callback execution
      // time between user clicks; longer waits (up to 86400s) are still allowed.
      if (slot.untouchedMs >= MAX_TIMER_RUN_MS) return;
    } else {
      slot.heard += 1;
      slot.untouchedMs = 0;
    }
    const started = fromTimer ? now() : 0;
    let encoded;
    try {
      encoded = encodeWire(msg);
    } catch (err) {
      destroySlot(key);
      emit({
        type: "failed",
        key,
        run,
        heard: slot.heard,
        error: err.message || "The message cannot be sent"
      });
      return;
    }
    const ok = withBuffer(encoded, (ptr, len) => wasm._component_update(slot.handle, ptr, len));
    if (!ok) {
      const error = readOutError(slot.handle);
      destroySlot(key);
      emit({ type: "failed", key, run, heard: slot.heard, error });
      return;
    }
    const bytes = readOutBytes(slot.handle);
    let effects = [];
    if (bytes.length) {
      try {
        const decoded = decodeWire(bytes);
        if (Array.isArray(decoded)) effects = decoded;
      } catch (err) {
        destroySlot(key);
        emit({
          type: "failed",
          key,
          run,
          heard: slot.heard,
          error: err.message || "The component's effects cannot be read"
        });
        return;
      }
    }

    const drew = renderSlot(slot);
    if (fromTimer) {
      slot.untouchedMs += Math.max(0, now() - started);
    }
    if (!drew) return;

    let sent = false;
    let timerScheduled = false;
    for (let i = 0; i < effects.length; i++) {
      const effect = effects[i];
      if (!effect || typeof effect !== "object") continue;
      if (effect.effect === "send" && !fromTimer && !sent) {
        sent = true;
        emit({
          type: "sent",
          key,
          run,
          summary: typeof effect.summary === "string" ? effect.summary : "",
          data: effect.data === undefined ? null : effect.data
        });
      } else if (
        effect.effect === "timer" &&
        !timerScheduled &&
        typeof effect.after === "number" &&
        slot.untouchedMs < MAX_TIMER_RUN_MS
      ) {
        timerScheduled = true;
        const delayMs = Math.max(1000, Math.min(86400 * 1000, Math.round(effect.after * 1000)));
        cancelTimer(slot);
        const timerMsg = effect.msg;
        slot.timerId = schedule(() => {
          slot.timerId = null;
          deliver(key, run, timerMsg, true);
        }, delayMs);
      }
    }
  }

  function clear() {
    for (const key of Array.from(slots.keys())) {
      destroySlot(key);
    }
  }

  return {
    load,
    send(key, run, msg) {
      deliver(key, run, msg, false);
    },
    drop: destroySlot,
    clear,
    size() {
      return slots.size;
    }
  };
}

// Worker entrypoint when loaded as `new Worker("luau-worker.js", { type: "module" })`.
if (typeof self !== "undefined" && typeof self.postMessage === "function") {
  let runtimePromise = null;
  const queue = [];

  function ensureRuntime() {
    if (!runtimePromise) {
      runtimePromise = createSheprdLuau().then(wasm =>
        createRuntime(wasm, msg => self.postMessage(msg))
      );
    }
    return runtimePromise;
  }

  function handle(runtime, data) {
    if (!data || typeof data !== "object") return;
    switch (data.type) {
      case "load":
        runtime.load(data.key, data.run, data.source);
        break;
      case "send":
        runtime.send(data.key, data.run, data.msg);
        break;
      case "drop":
        runtime.drop(data.key);
        break;
      case "clear":
        runtime.clear();
        break;
    }
  }

  let readyRuntime = null;
  let initFailed = null;

  self.onmessage = ({ data }) => {
    if (readyRuntime) {
      handle(readyRuntime, data);
      return;
    }
    if (initFailed) {
      if (data && data.type === "load") {
        self.postMessage({
          type: "failed",
          key: data.key,
          run: data.run,
          heard: 0,
          error: initFailed
        });
      }
      return;
    }
    queue.push(data);
    if (queue.length === 1) {
      ensureRuntime()
        .then(runtime => {
          readyRuntime = runtime;
          while (queue.length) {
            handle(runtime, queue.shift());
          }
        })
        .catch(err => {
          initFailed = (err && err.message) || "Could not load the Luau runtime";
          while (queue.length) {
            const item = queue.shift();
            if (item && item.type === "load") {
              self.postMessage({
                type: "failed",
                key: item.key,
                run: item.run,
                heard: 0,
                error: initFailed
              });
            }
          }
        });
    }
  };
}
