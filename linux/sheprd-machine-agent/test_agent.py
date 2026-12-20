"""Unit tests for the Linux Wayland guest agent protocol, capture, input, and recovery."""

from __future__ import annotations

import base64
import json
import os
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import agent  # noqa: E402
import stream  # noqa: E402
import wayland  # noqa: E402


def make_png(width: int, height: int) -> bytes:
    ihdr_data = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    ihdr = struct.pack(">I", len(ihdr_data)) + b"IHDR" + ihdr_data + b"\x00\x00\x00\x00"
    return wayland.PNG_SIGNATURE + ihdr


def make_jpeg(width: int, height: int) -> bytes:
    """Builds a minimal JPEG with a valid SOF0 marker encoding `(width, height)`."""
    sof0_payload = struct.pack(">BHHB", 8, height, width, 3) + b"\x01\x11\x00\x02\x11\x00\x03\x11\x00"
    return b"\xff\xd8\xff\xc0" + struct.pack(">H", len(sof0_payload) + 2) + sof0_payload + b"\xff\xd9"


def jpeg_dimensions(data: bytes) -> tuple[int, int] | None:
    """Parses `(width, height)` from a JPEG's SOF marker without decoding pixels."""
    if len(data) < 4 or data[0] != 0xFF or data[1] != 0xD8:
        return None
    i = 2
    sof_markers = {0xC0, 0xC1, 0xC2, 0xC3, 0xC5, 0xC6, 0xC7, 0xC9, 0xCA, 0xCB, 0xCD, 0xCE, 0xCF}
    while i < len(data):
        if data[i] != 0xFF:
            return None
        while i < len(data) and data[i] == 0xFF:
            i += 1
        if i >= len(data):
            return None
        marker = data[i]
        i += 1
        if marker in (0x00, 0x01) or 0xD0 <= marker <= 0xD8:
            continue
        if marker in (0xD9, 0xDA) or i + 2 > len(data):
            return None
        seg_len = struct.unpack(">H", data[i : i + 2])[0]
        if seg_len < 2 or i + seg_len > len(data):
            return None
        if marker in sof_markers:
            if seg_len < 7:
                return None
            height, width = struct.unpack(">HH", data[i + 3 : i + 7])
            return width, height
        i += seg_len
    return None


def exchange(server: agent.AgentServer, payload: dict) -> dict:
    client, peer = socket.socketpair()
    thread = threading.Thread(target=server.serve_connection, args=(peer,), daemon=True)
    thread.start()
    try:
        raw = json.dumps(payload).encode("utf-8")
        client.sendall(struct.pack(">I", len(raw)) + raw)
        header = agent.read_exactly(client, 4)
        assert header is not None
        (length,) = struct.unpack(">I", header)
        body = agent.read_exactly(client, length)
        assert body is not None
        return json.loads(body.decode("utf-8"))
    finally:
        client.close()
        thread.join(timeout=5.0)


class StubWaylandBackend(wayland.WaylandBackend):
    """Deterministic fake Wayland backend for testing without a live compositor."""

    def __init__(
        self,
        *,
        desktop_ready: bool = True,
        width: int = 1280,
        height: int = 800,
        scale: float = 1.0,
        has_swaymsg: bool = True,
        has_grim: bool = True,
        has_wtype: bool = True,
        png_bytes: bytes | None = None,
        jpeg_bytes: bytes | None = None,
        simulate_grim_geometry: bool = False,
    ) -> None:
        super().__init__(base_env={"PATH": os.environ.get("PATH", "/usr/bin:/bin")})
        self.desktop_ready = desktop_ready
        self.width = width
        self.height = height
        self.scale = scale
        self.has_swaymsg = has_swaymsg
        self.has_grim = has_grim
        self.has_wtype = has_wtype
        self.png_bytes = png_bytes if png_bytes is not None else make_png(width, height)
        self.jpeg_bytes = jpeg_bytes if jpeg_bytes is not None else b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\xff\xd9"
        self.simulate_grim_geometry = simulate_grim_geometry
        self.commands: list[list[str]] = []
        self.fail_on_cmd_substring: str | None = None

    def probe(self) -> wayland.SessionState:
        env = dict(self._base_env)
        if self.desktop_ready:
            env["WAYLAND_DISPLAY"] = "wayland-1"
            env["SWAYSOCK"] = "/run/user/1000/sway-ipc.1000.42.sock"
        return wayland.SessionState(
            env=env,
            desktop_ready=self.desktop_ready,
            display=wayland.DisplayInfo(self.width, self.height, self.scale)
            if self.desktop_ready
            else wayland.DisplayInfo(0, 0, 1.0),
            has_swaymsg=self.has_swaymsg,
            has_grim=self.has_grim,
            has_wtype=self.has_wtype,
        )

    def _run_tool(
        self, argv: list[str], env: dict[str, str], timeout: float = wayland.TOOL_TIMEOUT_S
    ) -> subprocess.CompletedProcess[bytes]:
        self.commands.append(argv)
        joined = " ".join(argv)
        if self.fail_on_cmd_substring and self.fail_on_cmd_substring in joined:
            return subprocess.CompletedProcess(argv, 1, b"", b"simulated failure")
        if argv[0] == "grim":
            if "jpeg" in argv:
                if self.simulate_grim_geometry:
                    if "-s" in argv:
                        factor = float(argv[argv.index("-s") + 1])
                        logical_w = self.width / self.scale
                        logical_h = self.height / self.scale
                        out_w = max(1, round(logical_w * factor))
                        out_h = max(1, round(logical_h * factor))
                    else:
                        out_w, out_h = self.width, self.height
                    return subprocess.CompletedProcess(argv, 0, make_jpeg(out_w, out_h), b"")
                return subprocess.CompletedProcess(argv, 0, self.jpeg_bytes, b"")
            return subprocess.CompletedProcess(argv, 0, self.png_bytes, b"")
        return subprocess.CompletedProcess(argv, 0, b"[]", b"")


class AgentProtocolTests(unittest.TestCase):
    def test_peer_cid_allows_only_host(self) -> None:
        self.assertTrue(agent.is_host_peer((2, 50000)))
        self.assertFalse(agent.is_host_peer((3, 50000)))
        self.assertFalse(agent.is_host_peer((1, 50000)))
        self.assertFalse(agent.is_host_peer("not-a-tuple"))

    def test_hello_reports_capabilities_and_geometry(self) -> None:
        backend = StubWaylandBackend(width=1440, height=900, scale=2.0)
        reply = exchange(agent.AgentServer(backend), {"op": "hello"})
        self.assertTrue(reply["ok"])
        self.assertEqual(reply["version"], 1)
        self.assertEqual((reply["width"], reply["height"], reply["scale"]), (1440, 900, 2.0))
        self.assertEqual(
            reply["capabilities"],
            {
                "exec": True,
                "screenshot": True,
                "pointer": True,
                "keyboard": True,
                "text": True,
                "desktop_ready": True,
            },
        )

    def test_hello_and_desktop_ops_report_not_ready_before_session_starts(self) -> None:
        backend = StubWaylandBackend(desktop_ready=False)
        server = agent.AgentServer(backend)
        hello = exchange(server, {"op": "hello"})
        self.assertTrue(hello["ok"])
        self.assertFalse(hello["capabilities"]["desktop_ready"])
        self.assertTrue(hello["capabilities"]["exec"])
        self.assertFalse(hello["capabilities"]["screenshot"])

        for req in [
            {"op": "screenshot"},
            {"op": "click", "x": 10, "y": 10, "button": "left", "count": 1},
            {"op": "type", "text": "hi"},
            {"op": "key", "key": "return", "modifiers": []},
        ]:
            reply = exchange(server, req)
            self.assertFalse(reply["ok"])
            self.assertEqual(reply["error"], "not_ready")

    def test_missing_tools_report_unsupported_capability(self) -> None:
        backend = StubWaylandBackend(has_grim=False, has_wtype=False)
        server = agent.AgentServer(backend)
        hello = exchange(server, {"op": "hello"})
        self.assertTrue(hello["capabilities"]["desktop_ready"])
        self.assertFalse(hello["capabilities"]["screenshot"])
        self.assertFalse(hello["capabilities"]["keyboard"])
        self.assertFalse(hello["capabilities"]["text"])

        shot = exchange(server, {"op": "screenshot"})
        self.assertFalse(shot["ok"])
        self.assertEqual(shot["error"], "unsupported")

        typed = exchange(server, {"op": "type", "text": "hello"})
        self.assertFalse(typed["ok"])
        self.assertEqual(typed["error"], "unsupported")

    def test_screenshot_validates_png_header_and_dimensions(self) -> None:
        backend = StubWaylandBackend(width=1280, height=800)
        reply = exchange(agent.AgentServer(backend), {"op": "screenshot"})
        self.assertTrue(reply["ok"])
        self.assertEqual((reply["width"], reply["height"]), (1280, 800))
        decoded = base64.b64decode(reply["png"])
        self.assertEqual(wayland.png_dimensions(decoded), (1280, 800))

        # Corrupt / non-PNG output from grim is rejected.
        bad_backend = StubWaylandBackend(png_bytes=b"not a png at all")
        bad_reply = exchange(agent.AgentServer(bad_backend), {"op": "screenshot"})
        self.assertFalse(bad_reply["ok"])
        self.assertEqual(bad_reply["error"], "failed")

        # Zero-sized PNG is rejected.
        zero_backend = StubWaylandBackend(png_bytes=make_png(0, 800))
        zero_reply = exchange(agent.AgentServer(zero_backend), {"op": "screenshot"})
        self.assertFalse(zero_reply["ok"])
        self.assertEqual(zero_reply["error"], "failed")

    def test_click_scales_pixel_coordinates_and_rejects_out_of_bounds(self) -> None:
        backend = StubWaylandBackend(width=2560, height=1600, scale=2.0)
        server = agent.AgentServer(backend)
        reply = exchange(server, {"op": "click", "x": 640, "y": 400, "button": "right", "count": 2})
        self.assertTrue(reply["ok"])
        sway_cmds = [cmd[-1] for cmd in backend.commands]
        self.assertEqual(
            sway_cmds,
            [
                "seat - cursor set 320.00 200.00",
                "seat - cursor press BTN_RIGHT",
                "seat - cursor release BTN_RIGHT",
                "seat - cursor press BTN_RIGHT",
                "seat - cursor release BTN_RIGHT",
            ],
        )

        # Out-of-bounds pixel coordinate is rejected cleanly.
        oob = exchange(server, {"op": "click", "x": 2560, "y": 100, "button": "left", "count": 1})
        self.assertFalse(oob["ok"])
        self.assertEqual(oob["error"], "invalid")

    def test_type_unicode_and_multiline_and_key_modifiers_release_cleanly(self) -> None:
        backend = StubWaylandBackend()
        server = agent.AgentServer(backend)
        reply = exchange(server, {"op": "type", "text": "Hello café 日本語 🚀\nline2\tend"})
        self.assertTrue(reply["ok"])
        self.assertEqual(
            backend.commands,
            [
                ["wtype", "-d", "8", "--", "Hello café 日本語 🚀"],
                ["wtype", "-d", "8", "-k", "Return"],
                ["wtype", "-d", "8", "--", "line2"],
                ["wtype", "-d", "8", "-k", "Tab"],
                ["wtype", "-d", "8", "--", "end"],
            ],
        )

        backend.commands.clear()
        key_reply = exchange(
            server, {"op": "key", "key": "a", "modifiers": ["control", "shift"]}
        )
        self.assertTrue(key_reply["ok"])
        self.assertEqual(
            backend.commands,
            [["wtype", "-d", "8", "-M", "ctrl", "-M", "shift", "-k", "a", "-m", "shift", "-m", "ctrl"]],
        )

        # `fn` modifier fails clearly as unsupported.
        fn_reply = exchange(server, {"op": "key", "key": "f1", "modifiers": ["fn"]})
        self.assertFalse(fn_reply["ok"])
        self.assertEqual(fn_reply["error"], "unsupported")

        # Unknown key fails as invalid.
        bad_key = exchange(server, {"op": "key", "key": "not_a_key", "modifiers": []})
        self.assertFalse(bad_key["ok"])
        self.assertEqual(bad_key["error"], "invalid")

    def test_exec_runs_commands_handles_timeout_and_truncates_output(self) -> None:
        backend = StubWaylandBackend(desktop_ready=False)
        server = agent.AgentServer(backend)
        with tempfile.TemporaryDirectory() as tmp:
            ok = exchange(
                server,
                {
                    "op": "exec",
                    "argv": [sys.executable, "-c", "import os; print(os.getcwd())"],
                    "cwd": tmp,
                    "timeout_ms": 5000,
                },
            )
            self.assertTrue(ok["ok"])
            self.assertEqual(ok["status"], 0)
            self.assertEqual(os.path.realpath(ok["stdout"].strip()), os.path.realpath(tmp))
            self.assertFalse(ok["timed_out"])

            # Timeout kills entire process group cleanly, including a child
            # that ignores SIGTERM and redirects output after the leader exits.
            pid_file = os.path.join(tmp, "child.pid")
            script = (
                "import os, signal, subprocess, sys, time; "
                "child = subprocess.Popen([sys.executable, '-c', "
                "'import signal, time; signal.signal(signal.SIGTERM, signal.SIG_IGN); time.sleep(30)'], "
                "stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); "
                f"open({pid_file!r}, 'w').write(str(child.pid)); "
                "time.sleep(30)"
            )
            slow = exchange(
                server,
                {
                    "op": "exec",
                    "argv": [sys.executable, "-c", script],
                    "timeout_ms": 300,
                },
            )
            self.assertTrue(slow["ok"])
            self.assertTrue(slow["timed_out"])
            child_pid = int(open(pid_file).read().strip())
            # Wait briefly for kernel process reaping after SIGKILL.
            for _ in range(20):
                try:
                    os.kill(child_pid, 0)
                except ProcessLookupError:
                    break
                time.sleep(0.05)
            with self.assertRaises(ProcessLookupError):
                os.kill(child_pid, 0)

    def test_exec_output_drain_shares_single_deadline(self) -> None:
        backend = StubWaylandBackend(desktop_ready=False)
        server = agent.AgentServer(backend)
        # Parent exits immediately while child closes stdout after 0.35s and
        # holds stderr open for 30s; shared 500ms timeout must kill stderr
        # promptly rather than granting a second full 500ms window.
        script = (
            "import subprocess, sys; "
            "subprocess.Popen([sys.executable, '-c', "
            "'import sys, time; time.sleep(0.35); sys.stdout.close(); time.sleep(30)'])"
        )
        start = time.monotonic()
        reply = exchange(
            server,
            {
                "op": "exec",
                "argv": [sys.executable, "-c", script],
                "timeout_ms": 500,
            },
        )
        elapsed = time.monotonic() - start
        self.assertTrue(reply["ok"])
        self.assertLess(elapsed, 0.85)

    def test_session_recovery_after_compositor_restart_picks_newest_sockets(self) -> None:
        with tempfile.TemporaryDirectory() as runtime_dir:
            old_wl = os.path.join(runtime_dir, "wayland-0")
            new_wl = os.path.join(runtime_dir, "wayland-1")
            x11_sock = os.path.join(runtime_dir, "X0")
            s1 = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            s2 = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            sx = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            try:
                s1.bind(old_wl)
                time.sleep(0.02)
                s2.bind(new_wl)
                sx.bind(x11_sock)
                backend = wayland.WaylandBackend(
                    base_env={
                        "XDG_RUNTIME_DIR": runtime_dir,
                        # Stale WAYLAND_DISPLAY and DISPLAY from a dead compositor:
                        "WAYLAND_DISPLAY": "wayland-stale",
                        "DISPLAY": ":99",
                    }
                )
                discovered = backend._discover_wayland_display(runtime_dir)
                self.assertEqual(discovered, "wayland-1")
                discovered_x11 = backend._discover_x11_display(runtime_dir)
                self.assertEqual(discovered_x11, ":0")
            finally:
                s1.close()
                s2.close()
                sx.close()

    def test_parse_sway_outputs_handles_focused_output_and_scale(self) -> None:
        payload = json.dumps(
            [
                {"name": "Virtual-2", "active": False, "focused": False, "scale": 1.0, "current_mode": {"width": 800, "height": 600}},
                {"name": "Virtual-1", "active": True, "focused": True, "scale": 1.5, "current_mode": {"width": 1920, "height": 1200}},
            ]
        ).encode("utf-8")
        info = wayland.parse_sway_outputs(payload)
        self.assertEqual(info, wayland.DisplayInfo(width=1920, height=1200, scale=1.5))

    def test_stopping_server_refuses_new_requests_cleanly(self) -> None:
        server = agent.AgentServer(StubWaylandBackend())
        server.request_stop()
        reply = exchange(server, {"op": "hello"})
        self.assertFalse(reply["ok"])
        self.assertEqual(reply["error"], "failed")

    def test_frame_returns_scaled_jpeg_and_omits_when_unchanged(self) -> None:
        backend = StubWaylandBackend(width=1280, height=800)
        server = agent.AgentServer(backend)
        first = exchange(server, {"op": "frame", "width": 640, "quality": 55})
        self.assertTrue(first["ok"])
        self.assertEqual(first["width"], 1280)
        self.assertEqual(first["height"], 800)
        self.assertIn("jpeg", first)
        self.assertEqual(base64.b64decode(first["jpeg"]), backend.jpeg_bytes)
        self.assertIn("-t", backend.commands[-1])
        self.assertIn("jpeg", backend.commands[-1])
        self.assertIn("55", backend.commands[-1])
        self.assertIn("0.5000", backend.commands[-1])

        second = exchange(server, {"op": "frame", "width": 640, "quality": 55, "since": first["hash"]})
        self.assertTrue(second["ok"])
        self.assertEqual(second["hash"], first["hash"])
        self.assertNotIn("jpeg", second)

        bad = exchange(server, {"op": "frame", "width": "wide"})
        self.assertFalse(bad["ok"])
        self.assertEqual(bad["error"], "invalid")

    def test_grim_scale_accounts_for_hidpi_and_omits_flag_at_native_width(self) -> None:
        self.assertEqual(
            wayland.grim_jpeg_argv(1600, 85, wayland.DisplayInfo(2560, 1600, 2.0)),
            ["grim", "-t", "jpeg", "-q", "85", "-s", "1.2500", "-"],
        )
        self.assertEqual(
            wayland.grim_jpeg_argv(960, 72, wayland.DisplayInfo(1920, 1200, 1.5)),
            ["grim", "-t", "jpeg", "-q", "72", "-s", "0.7500", "-"],
        )
        self.assertEqual(
            wayland.grim_jpeg_argv(2560, 88, wayland.DisplayInfo(2560, 1600, 2.0)),
            ["grim", "-t", "jpeg", "-q", "88", "-"],
        )
        self.assertEqual(
            wayland.grim_jpeg_argv(1600, 85, wayland.DisplayInfo(1280, 800, 1.0)),
            ["grim", "-t", "jpeg", "-q", "85", "-"],
        )

        # Verify parsed JPEG dimensions for integer and fractional HiDPI outputs
        # across both scaled and native requests (never half-res or oversized).
        cases = [
            (2560, 1600, 2.0, 1600, 85, (1600, 1000)),
            (2560, 1600, 2.0, 2560, 88, (2560, 1600)),
            (1920, 1200, 1.5, 960, 72, (960, 600)),
            (1920, 1200, 1.5, 1920, 88, (1920, 1200)),
            (2560, 1600, 1.25, 1600, 85, (1600, 1000)),
            (1920, 1080, 1.3333, 1280, 80, (1280, 720)),
        ]
        for disp_w, disp_h, scale, req_w, quality, (exp_w, exp_h) in cases:
            backend = StubWaylandBackend(
                width=disp_w, height=disp_h, scale=scale, simulate_grim_geometry=True
            )
            reply = exchange(agent.AgentServer(backend), {"op": "frame", "width": req_w, "quality": quality})
            self.assertTrue(reply["ok"])
            dims = jpeg_dimensions(base64.b64decode(reply["jpeg"]))
            self.assertIsNotNone(dims)
            assert dims is not None
            self.assertLessEqual(dims[0], disp_w)
            self.assertLessEqual(dims[1], disp_h)
            self.assertAlmostEqual(dims[0], exp_w, delta=1)
            self.assertAlmostEqual(dims[1], exp_h, delta=1)

        # Verify the binary push stream also produces expected HiDPI JPEG dimensions
        # before and after a live SHCF reconfigure to native width.
        stream_backend = StubWaylandBackend(
            width=2560, height=1600, scale=2.0, simulate_grim_geometry=True
        )
        server = agent.AgentServer(stream_backend)
        client, peer = socket.socketpair()
        thread = threading.Thread(target=server.serve_connection, args=(peer,), daemon=True)
        thread.start()
        try:
            req = json.dumps({"op": "stream", "width": 1600, "quality": 85, "max_fps": 20}).encode("utf-8")
            client.sendall(struct.pack(">I", len(req)) + req)
            client.settimeout(3.0)
            hdr = agent.read_exactly(client, 4)
            self.assertIsNotNone(hdr)
            assert hdr is not None
            (length,) = struct.unpack(">I", hdr)
            ack = json.loads(agent.read_exactly(client, length).decode("utf-8"))
            self.assertTrue(ack["ok"] and ack["stream"])

            f_hdr = agent.read_exactly(client, stream.HEADER_STRUCT.size)
            assert f_hdr is not None
            _, sw, sh, _, flags, jpeg_len = stream.HEADER_STRUCT.unpack(f_hdr)
            self.assertEqual((sw, sh, flags), (2560, 1600, 0))
            jpeg1 = agent.read_exactly(client, jpeg_len)
            assert jpeg1 is not None
            self.assertEqual(jpeg_dimensions(jpeg1), (1600, 1000))

            client.sendall(stream.CONFIG_STRUCT.pack(stream.CONFIG_MAGIC, 2560, 88, 20, 0))
            server._stream_wake.set()
            f_hdr2 = agent.read_exactly(client, stream.HEADER_STRUCT.size)
            assert f_hdr2 is not None
            _, sw2, sh2, _, flags2, jpeg_len2 = stream.HEADER_STRUCT.unpack(f_hdr2)
            self.assertEqual((sw2, sh2, flags2), (2560, 1600, 0))
            jpeg2 = agent.read_exactly(client, jpeg_len2)
            assert jpeg2 is not None
            self.assertEqual(jpeg_dimensions(jpeg2), (2560, 1600))
        finally:
            client.close()
            thread.join(timeout=5.0)

    def test_headless_sway_grim_hidpi_jpeg_dimensions(self) -> None:
        if not all(shutil.which(tool) for tool in ("sway", "swaymsg", "grim")):
            self.skipTest("requires sway, swaymsg, and grim on PATH")

        with tempfile.TemporaryDirectory(prefix="sheprd-sway-test-") as runtime_dir:
            os.chmod(runtime_dir, 0o700)
            cfg_path = os.path.join(runtime_dir, "sway.conf")
            with open(cfg_path, "w", encoding="utf-8") as cfg:
                cfg.write("output HEADLESS-1 resolution 2560x1600 scale 2\n")
            sway_sock = os.path.join(runtime_dir, f"sway-ipc.{os.getuid()}.test.sock")
            env = dict(os.environ)
            env.update(
                {
                    "XDG_RUNTIME_DIR": runtime_dir,
                    "SWAYSOCK": sway_sock,
                    "WLR_BACKENDS": "headless",
                    "WLR_LIBINPUT_NO_DEVICES": "1",
                    "WLR_RENDERER": "pixman",
                }
            )
            env.pop("WAYLAND_DISPLAY", None)
            env.pop("DISPLAY", None)
            proc = subprocess.Popen(
                ["sway", "-c", cfg_path],
                env=env,
                stdin=subprocess.DEVNULL,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            try:
                backend = wayland.WaylandBackend(base_env=env)
                state = None
                deadline = time.monotonic() + 5.0
                while time.monotonic() < deadline:
                    if proc.poll() is not None:
                        break
                    probed = backend.probe()
                    if probed.desktop_ready:
                        state = probed
                        break
                    time.sleep(0.05)
                if state is None:
                    self.skipTest("headless sway did not expose a Wayland output")

                sway_env = state.env
                for mode, scale, req_scaled, exp_scaled, exp_native in [
                    ("2560x1600", "2", 1600, (1600, 1000), (2560, 1600)),
                    ("1920x1200", "1.5", 960, (960, 600), (1920, 1200)),
                ]:
                    res = subprocess.run(
                        ["swaymsg", "-s", sway_env["SWAYSOCK"], "--", f"output HEADLESS-1 resolution {mode} scale {scale}"],
                        env=sway_env,
                        capture_output=True,
                        timeout=5.0,
                        check=False,
                    )
                    self.assertEqual(res.returncode, 0, res.stderr.decode("utf-8", errors="replace"))
                    target_scale = float(scale)
                    mode_deadline = time.monotonic() + 2.0
                    while time.monotonic() < mode_deadline:
                        probed = backend.probe()
                        if (
                            probed.desktop_ready
                            and probed.display.width == exp_native[0]
                            and probed.display.height == exp_native[1]
                            and abs(probed.display.scale - target_scale) < 0.01
                        ):
                            break
                        time.sleep(0.05)
                    try:
                        scaled_reply = backend.frame({"width": req_scaled, "quality": 85})
                        native_reply = backend.frame({"width": exp_native[0], "quality": 88})
                    except wayland.Refusal as exc:
                        if "jpeg" in exc.message.lower() or "unsupported" in exc.message.lower():
                            self.skipTest(f"grim JPEG support unavailable: {exc.message}")
                        raise

                    scaled_dims = jpeg_dimensions(base64.b64decode(scaled_reply["jpeg"]))
                    native_dims = jpeg_dimensions(base64.b64decode(native_reply["jpeg"]))
                    self.assertIsNotNone(scaled_dims)
                    self.assertIsNotNone(native_dims)
                    assert scaled_dims is not None and native_dims is not None
                    self.assertLessEqual(scaled_dims[0], exp_native[0])
                    self.assertLessEqual(scaled_dims[1], exp_native[1])
                    self.assertAlmostEqual(scaled_dims[0], exp_scaled[0], delta=2)
                    self.assertAlmostEqual(scaled_dims[1], exp_scaled[1], delta=2)
                    self.assertEqual(native_dims, exp_native)
            finally:
                proc.terminate()
                try:
                    proc.wait(timeout=3.0)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait(timeout=3.0)

    def test_stream_sends_binary_frames_reconfigures_and_stops_on_eof(self) -> None:
        backend = StubWaylandBackend(width=1280, height=800)
        server = agent.AgentServer(backend)
        client, peer = socket.socketpair()
        thread = threading.Thread(target=server.serve_connection, args=(peer,), daemon=True)
        thread.start()
        try:
            req = json.dumps({"op": "stream", "width": 640, "quality": 60, "max_fps": 10}).encode("utf-8")
            client.sendall(struct.pack(">I", len(req)) + req)
            client.settimeout(3.0)

            hdr = agent.read_exactly(client, 4)
            self.assertIsNotNone(hdr)
            (length,) = struct.unpack(">I", hdr)
            reply = json.loads(agent.read_exactly(client, length).decode("utf-8"))
            self.assertTrue(reply["ok"])
            self.assertTrue(reply["stream"])
            self.assertEqual((reply["width"], reply["height"]), (1280, 800))

            # First frame arrives as a binary SHFM header + raw JPEG.
            frame_hdr = agent.read_exactly(client, stream.HEADER_STRUCT.size)
            self.assertIsNotNone(frame_hdr)
            magic, w, h, hash1, flags, jpeg_len = stream.HEADER_STRUCT.unpack(frame_hdr)
            self.assertEqual(magic, stream.FRAME_MAGIC)
            self.assertEqual((w, h), (1280, 800))
            self.assertEqual(flags, 0)
            jpeg1 = agent.read_exactly(client, jpeg_len)
            self.assertEqual(jpeg1, backend.jpeg_bytes)

            # Live reconfigure via SHCF triggers a fresh frame with updated parameters.
            new_jpeg = b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\x02\xff\xd9"
            backend.jpeg_bytes = new_jpeg
            client.sendall(stream.CONFIG_STRUCT.pack(stream.CONFIG_MAGIC, 960, 75, 20, 0))
            server._stream_wake.set()

            frame_hdr2 = agent.read_exactly(client, stream.HEADER_STRUCT.size)
            self.assertIsNotNone(frame_hdr2)
            magic2, w2, h2, hash2, flags2, jpeg_len2 = stream.HEADER_STRUCT.unpack(frame_hdr2)
            self.assertEqual(magic2, stream.FRAME_MAGIC)
            self.assertEqual((w2, h2), (1280, 800))
            self.assertEqual(flags2, 0)
            self.assertNotEqual(hash2, hash1)
            jpeg2 = agent.read_exactly(client, jpeg_len2)
            self.assertEqual(jpeg2, new_jpeg)
            self.assertIn("75", backend.commands[-1])
        finally:
            client.close()
            thread.join(timeout=5.0)
        self.assertFalse(thread.is_alive())

    def test_recording_profile_and_preview_share_one_stream(self) -> None:
        client, peer = socket.socketpair()
        with client, peer:
            for width, quality, fps in [(2560, 85, 60), (960, 62, 20)]:
                client.sendall(stream.CONFIG_STRUCT.pack(stream.CONFIG_MAGIC, width, quality, fps, 0))
                self.assertEqual(
                    stream._poll_control(peer, 640, 60, 10),
                    (True, width, quality, fps, True),
                )

    def test_stream_requires_auth_token_when_configured(self) -> None:
        server = agent.AgentServer(StubWaylandBackend(), auth_token="t" * 32)
        reply = exchange(server, {"op": "stream", "width": 640, "quality": 60, "max_fps": 10})
        self.assertFalse(reply["ok"])
        self.assertEqual(reply["error"], "invalid")

    def test_virtio_serial_stream_serves_sequential_requests(self) -> None:
        server = agent.AgentServer(StubWaylandBackend())
        payload = json.dumps({"op": "hello"}).encode("utf-8")
        stream_in = bytearray(struct.pack(">I", len(payload)) + payload)
        stream_in.extend(struct.pack(">I", len(payload)) + payload)
        replies: list[dict[str, object]] = []

        def read_fn(n: int) -> bytes | None:
            if len(stream_in) < n:
                return None
            chunk = bytes(stream_in[:n])
            del stream_in[:n]
            return chunk

        self.assertTrue(agent.serve_stream(read_fn, replies.append, server))
        self.assertTrue(agent.serve_stream(read_fn, replies.append, server))
        self.assertFalse(agent.serve_stream(read_fn, replies.append, server))
        self.assertEqual(len(replies), 2)
        self.assertTrue(all(reply["ok"] for reply in replies))

    def test_auth_token_rejects_missing_or_wrong_secret_and_accepts_match(self) -> None:
        token = "a" * 32
        server = agent.AgentServer(StubWaylandBackend(), auth_token=token)
        missing = exchange(server, {"op": "hello"})
        self.assertFalse(missing["ok"])
        self.assertEqual(missing["error"], "invalid")

        wrong = exchange(server, {"op": "hello", "auth": "b" * 32})
        self.assertFalse(wrong["ok"])
        self.assertEqual(wrong["error"], "invalid")

        ok = exchange(server, {"op": "hello", "auth": token})
        self.assertTrue(ok["ok"])

    def test_read_exact_fd_reads_frames_and_honors_stop_on_idle_hup(self) -> None:
        r_fd, w_fd = os.pipe()
        try:
            os.write(w_fd, b"abcd")
            self.assertEqual(agent._read_exact_fd(r_fd, 4, lambda: False), b"abcd")

            # Closing the write end produces POLLHUP/0-byte read; _read_exact_fd
            # must stay open (not raise) until should_stop() fires.
            os.close(w_fd)
            w_fd = -1
            stop_flag = False

            def trigger_stop() -> None:
                nonlocal stop_flag
                time.sleep(0.08)
                stop_flag = True

            stopper = threading.Thread(target=trigger_stop, daemon=True)
            stopper.start()
            self.assertIsNone(agent._read_exact_fd(r_fd, 4, lambda: stop_flag))
            stopper.join(timeout=2.0)
            self.assertTrue(stop_flag)
        finally:
            os.close(r_fd)
            if w_fd != -1:
                os.close(w_fd)

    def test_tcp_mode_requires_strong_auth_token(self) -> None:
        with self.assertRaises(ValueError):
            agent.validate_tcp_auth_token(None)
        with self.assertRaises(ValueError):
            agent.validate_tcp_auth_token("short")
        with self.assertRaises(ValueError):
            agent.validate_tcp_auth_token("a" * 31 + " ")
        token = "t" * 32
        self.assertEqual(agent.validate_tcp_auth_token(token), token)

    def test_dispatch_connection_rejects_when_slots_exhausted(self) -> None:
        server = agent.AgentServer(StubWaylandBackend(), auth_token="t" * 32)
        slots = threading.BoundedSemaphore(1)
        self.assertTrue(slots.acquire(blocking=False))
        client, peer = socket.socketpair()
        try:
            self.assertFalse(agent.dispatch_connection(peer, server, slots, read_timeout_s=1.0))
            # Rejected peer socket is closed immediately, so client observes EOF.
            self.assertEqual(client.recv(16), b"")
        finally:
            client.close()
            slots.release()

    def test_move_scroll_and_drag_emit_bounded_sway_commands(self) -> None:
        backend = StubWaylandBackend(width=1280, height=800, scale=2.0)
        server = agent.AgentServer(backend)

        mv = exchange(server, {"op": "move", "x": 200, "y": 100})
        self.assertTrue(mv["ok"])
        self.assertEqual(backend.commands[-1][-1], "seat - cursor set 100.00 50.00")

        backend.commands.clear()
        scroll = exchange(server, {"op": "scroll", "x": 400, "y": 200, "delta_x": -1, "delta_y": 2})
        self.assertTrue(scroll["ok"])
        sway_cmds = [cmd[-1] for cmd in backend.commands]
        self.assertEqual(sway_cmds[0], "seat - cursor set 200.00 100.00")
        self.assertEqual(sway_cmds.count("seat - cursor press button5"), 2)
        self.assertEqual(sway_cmds.count("seat - cursor release button5"), 2)
        self.assertEqual(sway_cmds.count("seat - cursor press button6"), 1)
        self.assertEqual(sway_cmds.count("seat - cursor release button6"), 1)

        # Zero or out-of-range scroll deltas are refused before moving the cursor.
        zero = exchange(server, {"op": "scroll", "x": 10, "y": 10, "delta_x": 0, "delta_y": 0})
        self.assertFalse(zero["ok"])
        self.assertEqual(zero["error"], "invalid")
        huge = exchange(server, {"op": "scroll", "x": 10, "y": 10, "delta_y": 101})
        self.assertFalse(huge["ok"])
        self.assertEqual(huge["error"], "invalid")

        backend.commands.clear()
        drag = exchange(
            server,
            {"op": "drag", "from_x": 100, "from_y": 100, "to_x": 300, "to_y": 200, "button": "right"},
        )
        self.assertTrue(drag["ok"])
        sway_cmds = [cmd[-1] for cmd in backend.commands]
        self.assertEqual(sway_cmds[0], "seat - cursor set 50.00 50.00")
        self.assertEqual(sway_cmds[1], "seat - cursor press BTN_RIGHT")
        self.assertEqual(sway_cmds[-2], "seat - cursor set 150.00 100.00")
        self.assertEqual(sway_cmds[-1], "seat - cursor release BTN_RIGHT")

        # Mid-drag cursor failure still releases the held mouse button.
        backend.commands.clear()
        backend.fail_on_cmd_substring = "cursor set 70.00"
        failed = exchange(
            server,
            {"op": "drag", "from_x": 100, "from_y": 100, "to_x": 300, "to_y": 200},
        )
        self.assertFalse(failed["ok"])
        self.assertEqual(backend.commands[-1][-1], "seat - cursor release BTN_LEFT")

if __name__ == "__main__":
    unittest.main()
