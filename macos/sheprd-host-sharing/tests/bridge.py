"""Exercise HTTP and private IPC with a synthetic Mac. Never touch the desktop."""
import base64
import http.client
import json
from pathlib import Path
import socket
import ssl
import subprocess
import sys
import tempfile
import threading

binary = str(Path(sys.argv[1]).resolve())


def issue(store, label):
    encoded = subprocess.check_output(
        [binary, "token", "create", "--tokens", str(store), "--label", label, "--json"]
    )
    return json.loads(encoded)


def post(key, method, params, session=None, expected=200):
    connection = http.client.HTTPSConnection("127.0.0.1", 7476, timeout=5, context=trusted)
    headers = {"Authorization": "Bearer " + key, "Content-Type": "application/json"}
    if session:
        headers["Mcp-Session-Id"] = session
    body = json.dumps(dict(jsonrpc="2.0", id=1, method=method, params=params))
    connection.request("POST", "/mcp", body=body, headers=headers)
    response = connection.getresponse()
    assert response.status == expected, (method, response.status)
    value = json.loads(response.read() or b"{}")
    sid = response.getheader("Mcp-Session-Id")
    connection.close()
    return sid, value


def check(store, other):
    first = issue(store, "Tester")
    second = issue(store, "Observer")
    vm = issue(other, "VM only")
    process = subprocess.Popen(
        [binary, "host-bridge", str(store), "--saved", str(store.parent),
         "temporary-control:" + first["id"], "temporary-view:" + second["id"]],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE
    )
    seen = []

    def desktop():
        for line in process.stdout:
            message = json.loads(line)
            seen.append(message)
            action = message["action"]
            reply = dict(ok=True)
            if action["op"] == "request":
                reply["status"] = "pending" if len(seen) == 1 else "active"
            if action["op"] == "frame":
                # SOF geometry fixture, no screen content.
                jpeg = bytes.fromhex("ffd8ffc00011080168028003012200021101031101ffd9")
                reply.update(width=1280, height=720, jpeg=base64.b64encode(jpeg).decode(), hash="first")
            process.stdin.write(json.dumps(reply).encode() + b"\n")
            process.stdin.flush()

    try:
        assert json.loads(process.stdout.readline()) == {"ready": True}
        # A server with a different identity must fail before any HTTP
        # request or bearer credential is sent, even on the right port.
        wrong = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        wrong.load_verify_locations(cadata=certificate(store.parent / "other"))
        try:
            with wrong.wrap_socket(socket.create_connection(("127.0.0.1", 7476), timeout=5),
                                   server_hostname="127.0.0.1"):
                raise AssertionError("accepted the wrong host certificate")
        except ssl.SSLCertVerificationError:
            pass
        reader = threading.Thread(target=desktop, daemon=True)
        reader.start()
        init = {"protocolVersion": "2025-11-25"}
        post(vm["token"], "initialize", init, expected=401)
        key = first["token"]
        sid, value = post(key, "initialize", init)
        assert sid and value["result"]["serverInfo"]["name"] == "sheprd-host-sharing"
        post(second["token"], "tools/list", {}, sid, 403)
        viewer, _ = post(second["token"], "initialize", init)
        read_only = post(second["token"], "tools/list", {}, viewer)[1]["result"]["tools"]
        assert {t["name"] for t in read_only} == {"host_request", "host_release", "host_screenshot"}
        assert "error" in post(second["token"], "tools/call", {"name": "host_click"}, viewer)[1]
        tools = post(key, "tools/list", {}, sid)[1]["result"]["tools"]
        assert {t["name"] for t in tools} == {
            "host_request", "host_release", "host_screenshot", "host_key", "host_scroll",
            "host_drag", "host_click", "host_move", "host_type",
        }

        def call(name, **kwargs):
            return post(key, "tools/call", {"name": name, "arguments": kwargs}, sid)[1]

        assert "error" in call("vm_exec")
        assert "error" in call("host_exec")
        assert call("host_screenshot")["result"]["isError"]
        assert not seen
        assert call("host_request")["result"]["content"][0]["text"] == "pending"
        assert call("host_screenshot")["result"]["isError"]
        assert call("host_request")["result"]["content"][0]["text"] == "active"
        assert call("host_click", x=1, y=1)["result"]["isError"]
        assert call("host_screenshot")["result"]["structuredContent"]["click_scale"] == 2
        assert "result" in call("host_click", x=40, y=90)
        assert seen[-1]["action"]["x"] == 80 and seen[-1]["action"]["y"] == 180
        assert call("host_type", text="x" * 129)["result"]["isError"]
        assert "result" in call("host_release")
        assert call("host_screenshot")["result"]["isError"]
        assert all(m["tokenID"] == first["id"] and m["session"] == sid for m in seen)
        assert [m["action"]["op"] for m in seen] == ["request", "request", "frame", "click", "release"]
        subprocess.check_call([binary, "token", "revoke", first["id"], "--tokens", str(store)],
                              stdout=subprocess.DEVNULL)
        post(key, "tools/list", {}, sid, 401)
        print("Isolated credentials, session binding, scoped dispatch, scaling and release passed.")
    finally:
        process.terminate()
        process.wait(timeout=4)


def check_restart(root):
    control_store = root / "control.json"
    saved = issue(control_store, "Moltis")
    viewer = issue(root / "view.json", "Observer")
    temporary = issue(root / "first.json", "Visitor")
    init = {"protocolVersion": "2025-11-25"}
    for index, store in enumerate(["first.json", "second.json"]):
        grants = ["control:" + saved["id"], "view:" + viewer["id"]]
        if not index:
            grants.append("temporary-view:" + temporary["id"])
        process = subprocess.Popen(
            [binary, "host-bridge", str(root / store), "--saved", str(root), *grants],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        )
        try:
            assert json.loads(process.stdout.readline()) == {"ready": True}
            post(temporary["token"], "initialize", init, expected=401 if index else 200)
            for key, control in [(viewer["token"], False), (saved["token"], True)]:
                sid, _ = post(key, "initialize", init)
                tools = post(key, "tools/list", {}, sid)[1]["result"]["tools"]
                assert ("host_click" in {t["name"] for t in tools}) == control
            if index:
                subprocess.check_call([binary, "token", "revoke", saved["id"],
                                       "--tokens", str(control_store)], stdout=subprocess.DEVNULL)
                post(saved["token"], "tools/list", {}, sid, 401)
                post(saved["token"], "initialize", init, expected=401)
        finally:
            process.terminate()
            process.wait(timeout=4)
    print("Saved credentials and scopes survived a restart. Temporary and revoked keys rejected.")


def certificate(root):
    pem = subprocess.check_output([binary, "host-certificate", str(root)], text=True)
    assert "PRIVATE KEY" not in pem and pem.startswith("-----BEGIN CERTIFICATE-----")
    assert (root / "host-identity.pem").stat().st_mode & 0o777 == 0o600
    return pem


with tempfile.TemporaryDirectory() as root:
    trusted = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    trusted.load_verify_locations(cadata=certificate(Path(root)))
    check(Path(root) / "host.json", Path(root) / "vm.json")
    check_restart(Path(root))
