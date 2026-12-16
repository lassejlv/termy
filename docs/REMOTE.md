# Open a Linux VM in Termy on your Mac

Use a trusted, single-user Mac. **Any process on an allowed device can read your sessions and run commands as your Linux user.** Termy uses the Tailscale installation on each machine.

**Upgrading from the CLI-only build?** The earlier `55bbdf9` host and Mac app support `ctl`, not remote windows. Updating the binary does not replace a running host. Keep using `ctl` until you can save and finish work in **all** sessions, including detached ones. On the VM, check `~/.local/bin/termy ctl ls`, then use `~/.local/bin/termy server stop` when empty. It refuses to stop with sessions; `stop --yes` and `ctl shutdown` **end every session**. Sessions live in memory.

## 1. Install on the Linux VM

Choose one method on `x86_64` or `aarch64`. Neither overwrites `~/.local/bin/termy`. If it exists, inspect `ls -l ~/.local/bin/termy` and move only an obsolete file or link aside before installing.

**Build from [the tested window-capable revision](https://github.com/lassejlv/termy/commit/0e412ff4378db17b23799b5e42fb7c9136b457b7), not `main`.** On fresh Ubuntu 24.04, an administrator can install prerequisites once: `apt-get update && apt-get install build-essential ca-certificates git musl-tools python3 rustup`. Elsewhere use Git and the [headless build requirements](RELEASING.md#headless-linux-native-or-cross-build).

As your **normal user, not root**, paste this into Bash:

```bash
(
  set -eu
  dir=$(mktemp -d "$HOME/.termy-build.XXXXXXXX")
  trap 'rm -rf "$dir"' EXIT
  cd "$dir"
  rev=0e412ff4378db17b23799b5e42fb7c9136b457b7
  git init -q
  git fetch -q --depth 1 https://github.com/lassejlv/termy.git "$rev"
  git checkout -q --detach "$rev"
  rustup toolchain install 1.99.0 --profile minimal --target "$(uname -m)-unknown-linux-musl" --no-self-update
  RUSTUP_TOOLCHAIN=1.99.0 CARGO_BUILD_JOBS=2 scripts/package-server-linux.sh
  cd target/package
  pkg="termy-server-0.1.0-linux-$(uname -m)"
  sha256sum -c "$pkg.tgz.sha256"
  tar -xzf "$pkg.tgz"
  "./$pkg/install.sh"
)
```

**No compiler?** Copy the matching remote-window test archive (`.tgz`) and its `.tgz.sha256` from a trusted source into an empty directory on the VM. The older CLI-only archives have the same `0.1.0` filenames. These are unsigned test builds, not GitHub release assets. Checksums verify bytes, not the publisher. In that directory, as your normal user:

```sh
pkg="termy-server-0.1.0-linux-$(uname -m)"
sha256sum -c "$pkg.tgz.sha256" &&
  tar -xzf "$pkg.tgz" &&
  "./$pkg/install.sh"
```

The Linux package runs the host and CLI. It doesn't need a desktop.

## 2. Prepare the Mac and Tailscale

Sign both machines into the same [Tailscale network](https://tailscale.com/docs/install). On the VM use Linux 5.7+, `tailscaled`, `/usr/bin/tailscale` and the kernel interface `tailscale0`; on the Mac use `/Applications/Tailscale.app`. Limit [grants](https://tailscale.com/docs/reference/syntax/grants) to this Mac → VM on **TCP 43721**. Check for overlapping allow-all rules. Don't open a public port.

Move the matching remote-window `Termy.app` to Applications, open it and choose **Window → Install Termy CLI…**. On the Mac:

```sh
export PATH="$HOME/.local/bin:$PATH"
command -v termy
termy --help
termy remote discover
termy remote identity
```

Check that help lists `termy connect`. If the CLI path is wrong, use `/Applications/Termy.app/Contents/MacOS/termy` instead of `termy`. Discovery lists devices, not services.

## 3. Share on the VM

For untagged devices owned by the same Tailscale user:

```bash
~/.local/bin/termy server start --tailscale
```

If either device is tagged, or to allow **only this Mac**, run this **instead**. Paste the **Mac node fingerprint** (`sha256:…`) from `termy remote identity` on the Mac:

```bash
read -rp 'Mac node fingerprint: ' node &&
  ~/.local/bin/termy server start --tailscale --allow-node "$node"
```

Run `~/.local/bin/termy server status` on the VM. Note the PID and **service fingerprint**. This second fingerprint is *not* the Mac's.

## 4. Pair on the Mac

Copy the `termy remote add build … --fingerprint …` command from the VM's status. Verify the full fingerprint against the trusted VM console, then run it on the Mac. The VM's unique MagicDNS name can replace the IP. Continue only if enrollment prints `build`. If you already paired this VM, keep the existing alias and pins.

```sh
termy ctl --server build status --json
termy ctl --server build ls --json
```

Check the PID against the VM and look for `"view_protocol":"termy-view/1"` in the status. An empty session list is fine. If the field is missing, the running host is CLI-only. Without `--server build`, `termy ctl` controls the Mac.

## 5. Open a window

For a **new** session, run this on the Mac:

```sh
termy connect build
```

Check `Remote build` and the session ID at the bottom. Run `uname -sm` in the window. From a **second Mac terminal**, `termy ctl --server build ls --json` shows that same session as attached. Use **⌘T** for a new remote tab. Use [the CLI](CONTROL.md#4-open-a-remote-window) for sessions and splits.

**Close the window** to detach, not the tab. To reopen it or attach to an existing session, find its ID with `termy ctl --server build ls --json` and check `"attached":false`. Substitute that ID for `s1`:

```sh
termy connect build --session s1
```

An explicit ID never creates a session or takes one over. Connection failures never open a local shell. On a dropped link, input pauses and Termy retries only the same host instance and session. Nothing is replayed. Check what ran before retrying; after a host restart, list sessions again because IDs can be reused.

## Disconnect or troubleshoot

- **Disconnect:** `~/.local/bin/termy server unshare` on the VM keeps sessions alive. Unshare before changing policy. `termy remote remove build` on the Mac only forgets the alias.
- **Unavailable:** check logins, grants and VM `server status`. [Enable sharing again](CONTROL.md#share-over-tailscale) after a restart.
- **Name taken or key changed:** verify the VM and new fingerprint independently before removing and re-adding `build`.
