from pathlib import Path
import json
import shutil
import subprocess as sp
import sys
import time

from tailnet import CLIENT, HOST, MODE, setup


def test(host_binary, runner, test_name="isolated_remote_window"):
    with open(host_binary, "rb") as host_file, open(runner, "rb") as tests:
        child, ns = setup()
        for source, name in [(host_file, "termy"), (tests, "viewer")]:
            with Path(name).open("wb") as dest:
                shutil.copyfileobj(source, dest)
            Path(name).chmod(0o755)

    def command(home, *args):
        path = "/usr/bin:/bin" if home == HOST else "/client-only:/usr/bin:/bin"
        return ([] if home == HOST else ns) + [
            "setpriv", "--no-new-privs", "--inh-caps=-all", "--ambient-caps=-all",
            "--bounding-set=-all", "--", "env", "-i", f"HOME={home}", "SHELL=/bin/sh",
            f"PATH={path}", f"TERMY_RUNTIME_DIR={home}/run", *args,
        ]

    def host(*args):
        return sp.check_output(command(HOST, "/tmp/termy", *args), text=True, timeout=10).strip()

    def share():
        host("server", "start", "--tailscale")

    try:
        config = HOST / ".config/termy/config.toml"
        config.parent.mkdir(parents=True)
        config.write_text('[shell]\nprogram="/bin/sh"\nargs=["-i"]\n')
        share()
        status = json.loads(host("server", "status", "--json"))["result"]
        assert status["view_protocol"] == "termy-view/1"
        sp.check_call(command(CLIENT, "/tmp/termy", "remote", "add", "fixture", "build",
                              "--fingerprint", status["fingerprint"]))
        assert host("ctl", "session", "new", "existing", "--", "/bin/sh", "-i") == "s1"
        proc = sp.Popen(command(CLIENT, "TERMY_VIEW_FIXTURE=1", "/tmp/viewer", "--ignored",
                                "--exact", test_name, "--nocapture"),
                        text=True, stdout=sp.PIPE, stdin=sp.PIPE)
        for line in proc.stdout:
            if not line.startswith("fixture:"):
                print(line, end="")
                continue
            step = line.strip().removeprefix("fixture:")
            print("viewer:", step, flush=True)
            if step == "unshare":
                host("server", "unshare")
                assert json.loads(host("server", "status", "--json"))["result"]["detached"] == 1
                host("ctl", "send", "-s", "s1", "--enter", "printf '%s%s\\n' detached -output")
            elif step == "share":
                share()
            elif step == "revoke":
                MODE.write_text("revoked")
                time.sleep(2.1)
                host("ctl", "send", "-s", "s1", "--enter", "printf denied-output")
            elif step == "permit":
                MODE.write_text("owner")
            elif step == "restart":
                host("server", "stop", "--yes")
                share()
                assert host("ctl", "session", "new", "replacement") == "s1"
            elif step == "change-profile":
                profile = CLIENT / ".local/state/termy/remotes/fixture.json"
                data = json.loads(profile.read_text())
                data["pin"] = "sha256:" + "0" * 64
                profile.write_text(json.dumps(data))
                host("server", "unshare")
            else:
                raise AssertionError(line)
            proc.stdin.write("ok\n")
            proc.stdin.flush()
        assert proc.wait(timeout=10) == 0
        assert not (CLIENT / "run").exists()
        assert not (HOST / "startup-leak").exists()
    finally:
        host("server", "stop", "--yes")
        child.stdin.close()
        child.wait()


if __name__ == "__main__":
    test(*sys.argv[1:])
