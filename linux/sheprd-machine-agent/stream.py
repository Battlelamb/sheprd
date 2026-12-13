"""Persistent raw-binary JPEG stream over vsock for the Linux Wayland guest agent.

Speaks the same wire format as `macos/sheprd-machine-agent/Stream.swift`:
  1. Initial 4-byte length-prefixed JSON reply: `{"ok": true, "stream": true, "width": W, "height": H}`
  2. Guest -> Host 28-byte big-endian binary frames:
     `[4B "SHFM"][u32 screen_w][u32 screen_h][u64 hash][u32 flags][u32 jpeg_len][raw JPEG]`
     (`flags == 1` with `jpeg_len == 0` is a heartbeat while the screen is idle)
  3. Host -> Guest 12-byte big-endian live reconfigure (optional):
     `[4B "SHCF"][u32 width][u8 quality][u8 max_fps][u16 reserved]`

Probes the Wayland/Sway session once, skips sending identical frames (0 image
bytes when idle), backs off cleanly while unchanged, and wakes immediately when
the agent executes an input or command action.
"""

from __future__ import annotations

import hashlib
import select
import socket
import struct
import threading
import time
from typing import Any

from wayland import Refusal, WaylandBackend

FRAME_MAGIC = b"SHFM"
CONFIG_MAGIC = b"SHCF"
HEADER_STRUCT = struct.Struct(">4sIIQII")
CONFIG_STRUCT = struct.Struct(">4sIBBH")
FLAG_HEARTBEAT = 1
MAX_STREAM_JPEG_BYTES = 4 << 20
HEARTBEAT_INTERVAL_S = 5.0
MAX_IDLE_INTERVAL_S = 1.0


def _clamp(value: int, lo: int, hi: int) -> int:
    return max(lo, min(hi, value))


def _fast_hash64(width: int, height: int, jpeg: bytes) -> int:
    digest = hashlib.blake2b(
        struct.pack(">II", width, height) + jpeg, digest_size=8
    ).digest()
    return struct.unpack(">Q", digest)[0]


def _pack_frame(
    screen_w: int, screen_h: int, frame_hash: int, flags: int, jpeg: bytes
) -> bytes:
    return HEADER_STRUCT.pack(
        FRAME_MAGIC, screen_w, screen_h, frame_hash, flags, len(jpeg)
    ) + jpeg


def _poll_control(
    conn: socket.socket,
    width: int,
    quality: int,
    max_fps: int,
) -> tuple[bool, int, int, int, bool]:
    """Non-blocking read of pending `SHCF` control frames; returns
    `(alive, width, quality, max_fps, reconfigured)`."""
    reconfigured = False
    while True:
        try:
            ready, _, _ = select.select([conn], [], [], 0.0)
        except (OSError, ValueError):
            return False, width, quality, max_fps, reconfigured
        if not ready:
            return True, width, quality, max_fps, reconfigured
        try:
            chunk = conn.recv(CONFIG_STRUCT.size)
        except OSError:
            return False, width, quality, max_fps, reconfigured
        if not chunk:
            return False, width, quality, max_fps, reconfigured
        while len(chunk) < CONFIG_STRUCT.size:
            try:
                more = conn.recv(CONFIG_STRUCT.size - len(chunk))
            except OSError:
                return False, width, quality, max_fps, reconfigured
            if not more:
                return False, width, quality, max_fps, reconfigured
            chunk += more
        magic, new_w, new_q, new_fps, _ = CONFIG_STRUCT.unpack(chunk)
        if magic == CONFIG_MAGIC:
            width = _clamp(new_w, 160, 2560)
            quality = _clamp(new_q, 20, 95)
            max_fps = _clamp(new_fps, 1, 60)
            reconfigured = True


def run_stream(
    conn: socket.socket,
    backend: WaylandBackend,
    request: dict[str, Any],
    send_reply: Any,
    wake_event: threading.Event,
    is_stopping: Any,
) -> None:
    raw_width = request.get("width", 960)
    raw_quality = request.get("quality", 65)
    raw_fps = request.get("max_fps", 15)
    if (
        isinstance(raw_width, bool)
        or not isinstance(raw_width, int)
        or isinstance(raw_quality, bool)
        or not isinstance(raw_quality, int)
        or isinstance(raw_fps, bool)
        or not isinstance(raw_fps, int)
    ):
        send_reply(Refusal("invalid", "stream width, quality, and max_fps must be integers").reply())
        return

    width = _clamp(raw_width, 160, 2560)
    quality = _clamp(raw_quality, 20, 95)
    max_fps = _clamp(raw_fps, 1, 60)

    state = backend.probe()
    if not state.desktop_ready:
        send_reply(Refusal("not_ready", "Wayland desktop session is not ready yet").reply())
        return
    if not state.has_grim:
        send_reply(
            Refusal("unsupported", "screen capture is unavailable because grim is not installed").reply()
        )
        return

    full_w = state.display.width
    full_h = state.display.height
    send_reply({"ok": True, "stream": True, "width": full_w, "height": full_h})

    conn.settimeout(5.0)
    last_hash: int | None = None
    last_sent_at = time.monotonic()
    unchanged_streak = 0
    consecutive_errors = 0

    while not is_stopping():
        alive, width, quality, max_fps, reconfigured = _poll_control(
            conn, width, quality, max_fps
        )
        if not alive:
            break
        if reconfigured:
            last_hash = None
            unchanged_streak = 0

        scale = min(1.0, max(0.1, width / full_w)) if full_w > 0 else 1.0
        target_w = min(full_w, width) if full_w > 0 else width
        target_h = max(1, (full_h * target_w) // full_w) if full_w > 0 else 1
        argv = ["grim", "-t", "jpeg", "-q", str(quality), "-s", f"{scale:.4f}", "-"]

        started = time.monotonic()
        try:
            res = backend._run_tool(argv, state.env, timeout=5.0)
        except Refusal:
            consecutive_errors += 1
            if consecutive_errors >= 3:
                state = backend.probe()
                if not state.desktop_ready:
                    break
                full_w, full_h = state.display.width, state.display.height
                consecutive_errors = 0
            time.sleep(0.25)
            continue

        if res.returncode != 0 or len(res.stdout) < 4 or res.stdout[:2] != b"\xff\xd8":
            consecutive_errors += 1
            if consecutive_errors >= 3:
                state = backend.probe()
                if not state.desktop_ready:
                    break
                full_w, full_h = state.display.width, state.display.height
                consecutive_errors = 0
            time.sleep(0.25)
            continue

        consecutive_errors = 0
        jpeg = res.stdout
        if len(jpeg) > MAX_STREAM_JPEG_BYTES:
            time.sleep(0.25)
            continue

        frame_hash = _fast_hash64(target_w, target_h, jpeg)
        now = time.monotonic()
        if frame_hash != last_hash:
            last_hash = frame_hash
            last_sent_at = now
            unchanged_streak = 0
            try:
                conn.sendall(_pack_frame(full_w, full_h, frame_hash, 0, jpeg))
            except OSError:
                break
        else:
            unchanged_streak = min(unchanged_streak + 1, 6)
            if now - last_sent_at >= HEARTBEAT_INTERVAL_S:
                last_sent_at = now
                try:
                    conn.sendall(_pack_frame(full_w, full_h, frame_hash, FLAG_HEARTBEAT, b""))
                except OSError:
                    break

        base_interval = 1.0 / max(1, max_fps)
        interval = min(MAX_IDLE_INTERVAL_S, base_interval * (1 << min(unchanged_streak, 4)))
        elapsed = time.monotonic() - started
        wait = max(0.0, interval - elapsed)
        if wait > 0:
            if wake_event.wait(timeout=wait):
                wake_event.clear()
                unchanged_streak = 0
