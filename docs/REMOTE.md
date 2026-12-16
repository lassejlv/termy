# Control a Linux VM from your Mac

**CLI only.** Any process on an allowed device can read your VM sessions and run commands as your Linux user. Use a trusted Mac.

## 1. Install on the Linux VM

Choose one method on `x86_64` or `aarch64`. Neither overwrites `~/.local/bin/termy`.

**Build from [pinned source](https://github.com/lassejlv/termy/commit/55bbdf90f7f316a8a8b0f1a3322afb6e2c3e8a82), not `main`.** On fresh Ubuntu 24.04, an administrator can install prerequisites once: `apt-get update && apt-get install build-essential ca-certificates git musl-tools python3 rustup`. Elsewhere use Git and the [headless build requirements](RELEASING.md#headless-linux-native-or-cross-build).

As your **normal user, not root**, paste this into Bash:

```bash
(
  set -eu
  dir=$(mktemp -d "$HOME/.termy-build.XXXXXXXX")
  trap 'rm -rf "$dir"' EXIT
  cd "$dir"
  rev=55bbdf90f7f316a8a8b0f1a3322afb6e2c3e8a82
  git init -q
  git fetch -q --depth 1 https://github.com/lassejlv/termy.git "$rev"
  git checkout -q --detach "$rev"
  rustup toolchain install 1.99.0 --profile minimal --target "$(uname -m)-unknown-linux-musl" --no-self-update
  RUSTUP_TOOLCHAIN=1.99.0 CARGO_BUILD_JOBS=2 scripts/package-server-linux.sh
  cd target/package
  pkg="termy-server-0.1.0-linux-$(uname -m)"
  tar -xzf "$pkg.tgz"
  "./$pkg/install.sh"
)
```

**No compiler?** Copy the matching unsigned test archive (`.tgz`) and `.tgz.sha256` from a trusted source into an empty directory on the VM. These aren't GitHub release assets. Checksums verify bytes, not the publisher. In that directory, as your normal user:

```sh
pkg="termy-server-0.1.0-linux-$(uname -m)"
sha256sum -c "$pkg.tgz.sha256" &&
  tar -xzf "$pkg.tgz" &&
  "./$pkg/install.sh"
```

Check that `~/.local/bin/termy remote --help` lists `remote add`. If installation says “already exists”, inspect `ls -l ~/.local/bin/termy` and move an obsolete file or link aside before retrying.

## 2. Prepare the Mac and Tailscale

Sign both machines into the same [Tailscale network](https://tailscale.com/docs/install). On the VM use Linux 5.7+, `tailscaled`, `/usr/bin/tailscale` and the kernel interface `tailscale0`; on the Mac use `/Applications/Tailscale.app`. Limit [grants](https://tailscale.com/docs/reference/syntax/grants) to this Mac → VM on **TCP 43721**. Check for overlapping allow-all rules. Don't open a public port.

Move the matching remote-enabled `Termy.app` to Applications, open it and choose **Window → Install Termy CLI…**. On the Mac:

```sh
export PATH="$HOME/.local/bin:$PATH"
command -v termy
termy remote discover
termy remote identity
```

Discovery lists devices, not services. If the CLI path is wrong, use `/Applications/Termy.app/Contents/MacOS/termy` instead of `termy`.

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

## 4. Connect and test on the Mac

Copy the `termy remote add build … --fingerprint …` command from the VM's status. Verify the full fingerprint against the trusted VM console, then run it on the Mac. The VM's unique MagicDNS name can replace the IP. Continue only if enrollment prints `build`.

```sh
termy ctl --server build status --json
termy ctl --server build ls --json
```

Check that the PID matches the VM. An empty list is fine. This prints `Linux` and the VM hostname, then closes only the test session:

```sh
check=$(termy ctl --server build session new --no-focus -- sh -c 'uname -sn; sleep 30') &&
  termy ctl --server build wait -s "$check" Linux &&
  termy ctl --server build capture -s "$check" &&
  termy ctl --server build session close "$check"
```

Without `--server build`, `termy ctl` controls the Mac.

## Disconnect or troubleshoot

- **Disconnect:** `~/.local/bin/termy server unshare` on the VM keeps sessions alive. Unshare before changing policy. `termy remote remove build` on the Mac only forgets the alias.
- **Unavailable:** check logins, grants and VM `server status`. [Enable sharing again](CONTROL.md#share-over-tailscale) after a restart.
- **Name taken or key changed:** verify the VM and new fingerprint independently before removing and re-adding `build`.
- **Older host:** a new CLI doesn't replace a running server. [Save and close all sessions](CONTROL.md#tabs-in-the-window), run `~/.local/bin/termy server stop` from another terminal, then share again. `stop --yes` ends **all** sessions, including detached ones.
