#!/usr/bin/python3
import hashlib
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess as sp
import sys
import time


MODE = Path("/tmp/network-state")
HOST = Path("/tmp/host")
CLIENT = Path("/tmp/client")
CLI = "/usr/bin/tailscale"


def daemon():
    local = str(os.stat("/proc/self/ns/net").st_ino) == Path("/tmp/server-net").read_text()
    mode = MODE.read_text()
    if mode == "absent" and local:
        sys.exit(1)
    if mode == "pause" and local:
        (HOST / "checking").touch()
        while MODE.read_text() == "pause":
            time.sleep(0.01)

    def device(server):
        n = 1 if server else 2
        ips = [f"100.81.24.{n}"]
        if mode == "ipv6":
            ips = ([] if server else ips) + [f"fd7a:115c:a1e0::{n}"]
        return dict(
            ID="changed" if mode == "changed" and server else f"id{n}",
            PublicKey=f"key{n}", UserID=99 if mode == "revoked" and not server else 42,
            DNSName="build.test.ts.net." if server else "client.test.ts.net.",
            Tags=["tag:fixture"] if mode == "tagged" else None,
            Online=True, InNetworkMap=True, TailscaleIPs=ips,
        )

    if sys.argv[1:] == ["status", "--json"]:
        print(json.dumps({"Self": device(local), "Peer": {"other": device(not local)},
                          "BackendState": "Running", "TUN": True, "HaveNodeKey": True}))
        return
    assert sys.argv[1:3] == ["whois", "--json"]
    ip, port = sys.argv[3].rsplit(":", 1)
    ip = ip.strip("[]")
    assert int(port) > 0
    peer = device(ip in device(True)["TailscaleIPs"])
    assert ip in peer["TailscaleIPs"]
    if local and peer != device(local) and mode == "unknown":
        sys.exit(1)
    proof = dict(StableID=peer["ID"], User=peer["UserID"], Tags=peer["Tags"],
                 Key=peer["PublicKey"], Addresses=[ip + ("/128" if ":" in ip else "/32")])
    if local and mode == ("expiring-host" if peer == device(local) else "expiring-peer"):
        from datetime import datetime, timedelta, timezone
        proof["KeyExpiry"] = (datetime.now(timezone.utc) + timedelta(seconds=1)).isoformat()
    proof.update({"MachineAuthorized": True} if peer == device(local) else {"Online": True})
    print(json.dumps({"Node": proof, "UserProfile": {"ID": peer["UserID"], "LoginName": "fixture"}}))


def setup():
    assert os.getpid() == 1 and os.getuid() != 0 and socket.if_nameindex() == [(1, "lo")]
    script = Path(__file__).read_bytes()
    sp.check_call(["mount", "-t", "tmpfs", "-o", "mode=1777", "tmpfs", "/tmp"])
    os.chdir("/tmp")
    Path("/tmp/server-net").write_text(str(os.stat("/proc/self/ns/net").st_ino))
    MODE.write_text("owner")
    for home in [HOST, CLIENT]:
        home.mkdir(mode=0o700)
    mock = Path("/tmp/tailscale")
    mock.write_bytes(script)
    mock.chmod(0o755)
    sp.check_call(["mount", "--bind", mock, CLI])
    child = sp.Popen(["unshare", "--net", "--", "python3", "-c",
                      "import os,sys;print(os.getpid(),flush=True);sys.stdin.read()"],
                     stdin=sp.PIPE, stdout=sp.PIPE, text=True)
    peer = child.stdout.readline().strip()
    client = ["nsenter", "-t", peer, "-n", "--"]
    sp.check_call(["ip", "link", "add", "tailscale0", "type", "veth", "peer", "name", "other"])
    sp.check_call(["ip", "link", "set", "other", "netns", peer])
    sp.check_call(client + ["ip", "link", "set", "other", "name", "tailscale0"])
    for index, ns in enumerate([[], client], start=1):
        sp.check_call(ns + ["ip", "link", "set", "tailscale0", "up"])
        sp.check_call(ns + ["ip", "addr", "add", f"100.81.24.{index}/24", "dev", "tailscale0"])
    return child, client


def test(binary):
    with open(binary, "rb") as src:
        child, ns = setup()
        binary = Path("/tmp/termy")
        with binary.open("wb") as dest:
            shutil.copyfileobj(src, dest)
        binary.chmod(0o755)

    def command(home, args):
        path = "/usr/bin:/bin" if home == HOST else "/client-only:/usr/bin:/bin"
        return ([] if home == HOST else ns) + [
            "setpriv", "--no-new-privs", "--inh-caps=-all", "--ambient-caps=-all",
            "--bounding-set=-all", "--", "env", "-i", f"HOME={home}", "SHELL=/bin/sh",
            f"PATH={path}", f"TERMY_RUNTIME_DIR={home}/run", "TERMY_PANE=p999", binary, *args
        ]

    def run(home, *args, code=0, data=None):
        out = sp.run(command(home, args), capture_output=True, input=data, timeout=12)
        assert out.returncode == code, (args, code, out)
        if code in (0, 17):
            assert not out.stderr, out
            return out.stdout.decode().strip()
        assert not out.stdout, out
        return out.stderr.decode().strip()

    def host(*args, **kwargs):
        return run(HOST, *args, **kwargs)

    def client(*args, **kwargs):
        return run(CLIENT, *args, **kwargs)

    def remote(*args, **kwargs):
        return client("ctl", "--server", "build", *args, **kwargs)

    def status():
        return json.loads(host("server", "status", "--json"))["result"]

    def pending(home, args, marker):
        wait = sp.Popen(command(home, args), stdout=sp.PIPE, stderr=sp.PIPE)
        until = time.monotonic() + 10
        while not (HOST / marker).exists():
            assert time.monotonic() < until and wait.poll() is None
            time.sleep(0.02)
        return wait

    def waiting(marker):
        return pending(CLIENT, ["ctl", "--server", "build", "run", "--wait", "--", "sh", "-c",
                                f'touch "$HOME/{marker}"; exec sleep 45'], marker)

    try:
        host("ctl", "session", "new", "existing", "--", "/bin/sh", "-i")
        before = status()
        assert before["mode"] == "auto" and before["sharing"] == "local"
        MODE.write_text("absent")
        host("server", "start", "--tailscale", code=3)
        assert status() == before
        MODE.write_text("owner")
        host("server", "start", "--tailscale")
        shared = status()
        assert shared["pid"] == before["pid"] and shared["available"]
        assert "build.test.ts.net" in client("remote", "discover")
        add = ["remote", "add", "build", "build", "--fingerprint"]
        assert "mismatch" in client(*add, "sha256:" + "0"*64, code=3)
        client(*add, shared["fingerprint"])
        client(*add, shared["fingerprint"], code=2)
        assert (CLIENT / ".local/state/termy/remotes/build.json").stat().st_mode & 0o777 == 0o600
        assert next((HOST / ".local/state/termy").glob("share-*.key")).stat().st_mode & 0o777 == 0o600
        assert json.loads(remote("status", "--json"))["result"]["pid"] == before["pid"]
        pane = json.loads(remote("ls", "--json"))["result"][0]["tabs"][0]["panes"][0]
        right = remote("split", "right", "--", "/bin/sh", "-i")
        assert right != pane["id"] and right in remote("whoami")
        remote("send", "-p", pane["id"], "--stdin", "--enter", data=b"printf 'same:%s\\n' \"$$\"")
        marker = f"same:{pane['pid']}"
        remote("wait", "-p", pane["id"], marker)
        remote("wait", "-p", right, "absent", "--timeout-ms", "10", code=5)
        job = json.loads(remote("run", "--cwd", ".", "--wait", "--json", "--", "sh", "-c",
                                'printf "%s:%s" "$PWD" "$PATH"; exit 17', code=17))["result"]
        assert job["exit_code"] == 17
        assert "/tmp/host:/usr/bin:/bin" in remote("capture", "-p", job["pane"])
        for mode in ["unknown", "revoked", "tagged", "absent", "changed"]:
            MODE.write_text(mode)
            remote("status", code=3)
        for mode in ["expiring-host", "expiring-peer"]:
            MODE.write_text(mode)
            remote("session", "rename", "expires", code=3)
            assert "existing" in host("ctl", "session", "list")
        MODE.write_text("owner")
        wait = waiting("disconnect")
        wait.kill()
        wait.wait()
        assert marker in remote("capture", "-p", pane["id"])
        wait = waiting("started")
        MODE.write_text("revoked")
        assert wait.wait(timeout=6) == 3
        MODE.write_text("pause")
        sharing = pending(HOST, ["server", "start", "--tailscale"], "checking")
        host("server", "unshare")
        MODE.write_text("owner")
        assert sharing.wait(timeout=4) == 3 and status()["sharing"] == "local"
        MODE.write_text("tagged")
        host("server", "start", "--tailscale", code=3)
        node = client("remote", "identity")
        assert node == "sha256:" + hashlib.sha256(b"id2").hexdigest()
        host("server", "start", "--tailscale", "--allow-node", node)
        wait = waiting("shared")
        host("server", "unshare")
        assert wait.wait(timeout=3) == 3
        remote("status", code=3)
        assert status()["pid"] == before["pid"]
        assert marker in host("ctl", "capture", "-p", pane["id"])
        assert not (CLIENT / "run").exists()
        client("remote", "remove", "build")
        assert json.loads(client("remote", "list", "--json"))["result"] == []

        for index, prefix in enumerate([[], ns], start=1):
            sp.check_call(prefix + ["ip", "-6", "addr", "add", f"fd7a:115c:a1e0::{index}/64",
                                    "dev", "tailscale0", "nodad"])
        MODE.write_text("ipv6")
        host("server", "start", "--tailscale")
        assert status()["address"] == "fd7a:115c:a1e0::1"
        client(*add, shared["fingerprint"])
        assert marker in remote("capture", "-p", pane["id"])
    finally:
        host("server", "stop", "--yes")
        child.stdin.close()
        child.wait()


if __name__ == "__main__":
    if sys.argv[0] == CLI:
        daemon()
    else:
        test(os.path.abspath(sys.argv[1]))
