import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


cli = Path(sys.argv[1]).resolve(strict=True)
version = sys.argv[2]
windows = os.name == "nt"

with tempfile.TemporaryDirectory() as session:
    def mux(*args):
        command = [str(cli), "mux", "--session-dir", session, *args]
        with tempfile.TemporaryFile() as stdout, tempfile.TemporaryFile() as stderr:
            result = subprocess.run(
                command, stdin=subprocess.DEVNULL, stdout=stdout, stderr=stderr, timeout=30
            )
            if result.returncode:
                stderr.seek(0)
                raise RuntimeError(f"{args}: {stderr.read().decode(errors='replace')}")
            stdout.seek(0)
            return json.load(stdout)["result"]

    actual = subprocess.check_output([str(cli), "--version"], text=True, timeout=10).strip()
    if actual != f"termy {version}":
        raise RuntimeError(f"expected Termy {version}, got {actual!r}")

    try:
        pane = mux("create", "--shell", "powershell.exe" if windows else "/bin/sh")["id"]
        if windows:
            mux("wait", pane, "PS ", "--timeout-ms", "15000")
        command = "Write-Output ('TERMY_' + 'PTY_OK')" if windows else "printf 'TERMY_%s\\n' PTY_OK"
        mux("send", pane, command, "--enter")
        found = mux("wait", pane, "TERMY_PTY_OK", "--timeout-ms", "10000")
        if found["text"].strip() != "TERMY_PTY_OK":
            raise RuntimeError(f"missing PTY output: {found!r}")
        if windows:
            with (Path(session) / "endpoint.json").open() as endpoint:
                host_pid = int(json.load(endpoint)["pid"])
            checks = {
                "conpty.dll": f"(Get-Process -Id {host_pid} -Module).FileName",
                "OpenConsole.exe": "(Get-Process OpenConsole -ErrorAction Stop).Path",
            }
            for name, script in checks.items():
                output = subprocess.check_output(
                    ["powershell.exe", "-NoProfile", "-Command", script], text=True, timeout=10
                )
                paths = {os.path.normcase(line.strip()) for line in output.splitlines()}
                if os.path.normcase(str(cli.with_name(name))) not in paths:
                    raise RuntimeError(f"the PTY did not use the installed {name}")
            print("Packaged PTY loaded the release conpty.dll and ran OpenConsole.exe")
        print(f"{actual}: packaged CLI received TERMY_PTY_OK from the native PTY", flush=True)
    finally:
        if mux("status")["running"]:
            mux("shutdown", "--force")
